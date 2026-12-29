//! A lost HTTP acknowledgement must not wake a second turn. Keys are scoped
//! to paired-device sends and recorded alongside the owner's actual message.
use super::*;

pub(super) struct Receipt {
    key: String,
    team: String,
    fingerprint: String,
}

fn delivery_key(key: &str) -> Result<String> {
    let request = uuid::Uuid::try_parse(key).context("Invalid delivery ID")?;
    Ok(format!("device:{}", request.simple()))
}

impl Store {
    /// Called only after a successful keyed send or a validated replay.
    /// Keep client keys out of history and return the committed owner row.
    pub fn device_message_id(&self, key: &str, team: &str) -> Result<Option<String>> {
        let key = delivery_key(key)?;
        Ok(self.conn.query_row(
            "SELECT message_id FROM org_routed_requests WHERE idempotency_key=?1 AND team_id=?2",
            params![key, team],
            |r| r.get(0),
        ).optional()?)
    }

    /// Scope the key to one delivery on this connection. The action can answer
    /// locally or enqueue a model turn, both of which already use transactions.
    pub fn deliver_from_device<T>(
        &mut self,
        key: Option<&str>,
        team: &str,
        payload: &[u8],
        send: impl FnOnce(&mut Store) -> Result<T>,
    ) -> Result<Option<T>> {
        let Some(key) = key else {
            return send(self).map(Some);
        };
        let key = delivery_key(key)?;
        let fingerprint = crate::archive::sha256_hex(payload);
        let old: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT team_id, payload_hash FROM org_routed_requests WHERE idempotency_key=?1",
                [&key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((destination, original)) = old {
            if team != destination || original != fingerprint {
                bail!("This delivery ID belongs to another request.");
            }
            return Ok(None);
        }
        if self.device_request.is_some() {
            bail!("A device delivery is already active.");
        }
        self.device_request = Some(Receipt {
            key,
            team: team.into(),
            fingerprint,
        });
        let result = send(self);
        self.device_request = None;
        result.map(Some)
    }

    pub(super) fn record_device_message(&self, message: &Message) -> Result<()> {
        let Some(receipt) = &self.device_request else {
            return Ok(());
        };
        if message.from != USER && message.from != crate::assistant::DISCORD {
            return Ok(());
        }
        if self.conn.is_autocommit() || receipt.team != message.team_id {
            bail!("The owner message is outside the expected delivery transaction.");
        }
        // Never overwrite another attempt. The unique constraint also covers
        // a competing connection between the read and this transaction.
        self.conn.execute(
            "INSERT INTO org_routed_requests(idempotency_key,team_id,message_id,payload_hash,created_at)
             VALUES(?1,?2,?3,?4,?5)",
            params![receipt.key, receipt.team, message.id, receipt.fingerprint, message.created_at],
        )?;
        Ok(())
    }
}
