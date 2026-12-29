//! How a turn's output is read, and how the turn ends.
use super::stop_tests::{thread, Fixture};
use super::*;

mod dismiss_interrupted {
    use super::*;
    use crate::{assistant, threads};

    fn interrupted(in_thread: bool) -> (Fixture, Member, Message, i64) {
        let mut f = Fixture::new("exit 0");
        let data = f._tmp.path().join("data");
        let chat = if in_thread {
            threads::create(&mut f.s, &data, "Tågresan", None).unwrap()
        } else {
            assistant::ensure(&mut f.s, &data).unwrap()
        };
        let me = f.s.member_by_name(&chat.id, assistant::NAME).unwrap().unwrap();
        let request = f.s.send_message(&chat.id, USER, &me.name, "Boka tåget").unwrap();
        assert!(f.s.commit_turn_start(&me.id, std::slice::from_ref(&request.id), u32::MAX, "Jobbar", None).unwrap());
        f.sup.recover().unwrap();
        let rt = f.s.runtime(&me.id);
        assert_eq!(rt.status, RunStatus::Error);
        assert_eq!(rt.last_error.as_deref(), Some(recover::CUT_OFF));
        (f, me, request, rt.updated_at)
    }

    #[test]
    fn only_the_current_card_can_end_the_held_request() {
        let (f, me, request, at) = interrupted(true);
        assert_eq!(recover::dismissible_request(&f.s, &me.id).unwrap().unwrap().id, request.id);
        assert!(!f.sup.dismiss_interrupted(&me.id, at - 1, &request.id).unwrap(), "an earlier card was accepted");
        assert!(!f.sup.dismiss_interrupted(&me.id, at, "another-request").unwrap());
        assert_eq!(f.s.held_inputs(&me.id).unwrap(), [request.id.clone()]);
        assert!(f.sup.dismiss_interrupted(&me.id, at, &request.id).unwrap());
        assert!(!f.sup.dismiss_interrupted(&me.id, at, &request.id).unwrap(), "a second click was accepted");
        assert!(recover::dismissible_request(&f.s, &me.id).unwrap().is_none());
        assert!(!f.sup.try_resume_current(&me.id, Some((RunStatus::Error, at))).unwrap());
        assert!(f.s.pending_inbox(&me.id).unwrap().is_empty());
    }

    #[test]
    fn a_private_disk_stop_requires_chat_review_without_allowing_dismissal() {
        let mut f = Fixture::new("exit 0");
        let chat = threads::create(&mut f.s, &f._tmp.path().join("data"), "Tågresan", None).unwrap();
        let me = f.s.member_by_name(&chat.id, assistant::NAME).unwrap().unwrap();
        let request = f.s.send_message(&chat.id, USER, &me.name, "Boka tåget").unwrap();
        let ids = std::slice::from_ref(&request.id);
        assert!(f.s.commit_turn_start(&me.id, ids, u32::MAX, "Jobbar", None).unwrap());
        f.s.fail_turn(&me.id, ids, &format!("{INTERRUPTED}{}", leftovers::STOPPED), true).unwrap();

        let rt = f.s.runtime(&me.id);
        assert_eq!(rt.status, RunStatus::Error);
        assert!(recover::dismissible_request(&f.s, &me.id).unwrap().is_none());
        assert!(!f.sup.dismiss_interrupted(&me.id, rt.updated_at, &request.id).unwrap());
        assert_eq!(f.s.held_inputs(&me.id).unwrap(), ids);
        assert!(f.s.pending_inbox(&me.id).unwrap().is_empty());
        assert!(!recover::is_private_interruption(&f.team.id, &rt));
        assert!(recover::is_private_interruption(&chat.id, &rt), "a disk stop can interrupt work already performed");
    }

    #[test]
    fn stopping_a_queued_private_retry_keeps_it_out_of_the_next_message() {
        check_stopped_retry(false);
    }

    #[test]
    fn releasing_a_private_retry_before_spawn_respects_the_newer_stop() {
        check_stopped_retry(true);
    }

    fn check_stopped_retry(reserve: bool) {
        let (mut f, me, request, at) = interrupted(true);
        assert!(f.sup.try_resume_current(&me.id, Some((RunStatus::Error, at))).unwrap());
        let queued = |s: &Store| s.pending_inbox(&me.id).unwrap().into_iter().map(|m| m.id).collect::<Vec<_>>();
        let ids = std::slice::from_ref(&request.id);
        assert_eq!(queued(&f.s), ids);
        let other = f.s.send_message(&me.team_id, USER, &me.name, "Kontrollera tågets nummer").unwrap();
        let batch = queued(&f.s);
        if reserve {
            f.s.reserve_argument_turn(&me.id, &batch, ids).unwrap();
        }
        f.sup.owner_stop(&me.id).unwrap();
        if reserve {
            // The start sees cancellation before creating a process.
            f.s.release_argument_turn(&me.id, &batch, ids).unwrap();
        }
        let pause = f.s.runtime(&me.id);
        assert_eq!(pause.status, RunStatus::Paused);
        assert_eq!(f.s.held_inputs(&me.id).unwrap(), ids);
        let next = f.s.send_message(&me.team_id, USER, &me.name, "Visa bara tidtabellen").unwrap();
        assert_eq!(queued(&f.s), [other.id.clone(), next.id.clone()], "the new request must not bring back the stopped retry");

        assert!(f.sup.try_resume_current(&me.id, Some((RunStatus::Paused, pause.updated_at))).unwrap());
        assert_eq!(queued(&f.s), [request.id, other.id, next.id]);
    }

    #[test]
    fn a_private_pause_survives_restart_with_later_input_and_an_uncertain_reservation() {
        for released in [false, true] {
            let (mut f, me, request, at) = interrupted(true);
            assert!(f.sup.try_resume_current(&me.id, Some((RunStatus::Error, at))).unwrap());
            let other = f.s.send_message(&me.team_id, USER, &me.name, "Kontrollera tågnumret").unwrap();
            let batch = [request.id, other.id];
            let previous = &batch[..1];
            f.s.reserve_argument_turn(&me.id, &batch, previous).unwrap();
            f.sup.owner_stop(&me.id).unwrap();
            let later = f.s.send_message(&me.team_id, USER, &me.name, "Visa tidtabellen").unwrap();
            if released {
                // Only a confirmed cancellation before spawn can release the new part of the batch.
                f.s.release_argument_turn(&me.id, &batch, previous).unwrap();
            }

            let next = Supervisor::new(f.s.path().to_owned(), f._tmp.path().join("data"), "unused".into(), Arc::new(|_| None));
            next.recover().unwrap();
            let s = next.store().unwrap();
            assert_eq!(s.runtime(&me.id).status, RunStatus::Paused);
            let held = if released { previous } else { &batch[..] };
            assert_eq!(s.held_inputs(&me.id).unwrap(), held);
            let queued: Vec<String> = s.pending_inbox(&me.id).unwrap().into_iter().map(|m| m.id).collect();
            let mut expected = batch[held.len()..].to_vec();
            expected.push(later.id);
            assert_eq!(queued, expected, "released before restart: {released}");
        }
    }

    #[test]
    fn a_failed_reopen_after_restart_preserves_unstarted_private_deliveries_in_order() {
        check_failed_reopen(true);
    }

    #[test]
    fn a_failed_reopen_after_restart_keeps_uncertain_private_deliveries_for_review() {
        check_failed_reopen(false);
    }

    fn check_failed_reopen(unstarted: bool) {
        let (mut f, me, request, at) = interrupted(true);
        assert!(f.sup.try_resume_current(&me.id, Some((RunStatus::Error, at))).unwrap());
        let other = f.s.send_message(&me.team_id, USER, &me.name, "Räkna resdagarna").unwrap();
        let batch = [request.id, other.id];
        if unstarted {
            f.s.reserve_argument_turn(&me.id, &batch, &batch[..1]).unwrap();
        } else {
            // An older version saved a claim without proof that the process never read it.
            f.s.mark_delivered(&me.id, &batch).unwrap();
            recover::hold(&f.s, &me.id, &batch).unwrap();
        }
        f.sup.stop(&me.team_id).unwrap();

        let mut next = Supervisor::new(f.s.path().to_owned(), f._tmp.path().join("data"), "unused".into(), Arc::new(|_| None));
        next.recover().unwrap();
        let mut s = next.store().unwrap();
        assert!(!threads::resume(&s, |_| false).unwrap().contains(&me.team_id));
        let queued = |s: &Store| s.pending_inbox(&me.id).unwrap().into_iter().map(|m| m.text).collect::<Vec<_>>();
        let before = (queued(&s), s.held_inputs(&me.id).unwrap());
        let text = "Visa returresans tidtabell";
        assert!(next.deliver_personal(&mut s, &me.team_id, text.into()).is_err());
        assert!(crate::delegation::is_owner_stopped(&s, &me.team_id));
        assert!(!next.is_launched(&me.team_id));
        assert_eq!((queued(&s), s.held_inputs(&me.id).unwrap()), before);

        next.resolver = Arc::new(|_| Some(CliCommand::plain("unused")));
        next.deliver_personal(&mut s, &me.team_id, text.into()).unwrap();
        assert!(!crate::delegation::is_owner_stopped(&s, &me.team_id));
        if unstarted {
            assert_eq!(queued(&s), [other.text.as_str(), text]);
            assert!(s.held_inputs(&me.id).unwrap().is_empty());
        } else {
            assert_eq!(queued(&s), [text]);
            assert_eq!(s.held_inputs(&me.id).unwrap(), batch);
            let rt = s.runtime(&me.id);
            assert!(recover::is_private_interruption(&me.team_id, &rt));
            assert!(next.try_resume_current(&me.id, Some((RunStatus::Error, rt.updated_at))).unwrap());
            assert_eq!(queued(&s), [request.text.as_str(), other.text.as_str(), text]);
        }
        assert!(!next.is_running(&me.id));
    }

    #[test]
    fn a_private_stop_saved_before_queue_cleanup_survives_restart() {
        check_stop_before_queue_cleanup(false);
    }

    #[test]
    fn a_saved_chat_stop_does_not_replay_a_published_turn_after_restart() {
        check_stop_before_queue_cleanup(true);
    }

    fn check_stop_before_queue_cleanup(published: bool) {
        let (mut f, me, request, at) = interrupted(true);
        assert!(f.sup.try_resume_current(&me.id, Some((RunStatus::Error, at))).unwrap());
        if published {
            let ids = std::slice::from_ref(&request.id);
            assert!(f.s.commit_turn_start(&me.id, ids, u32::MAX, "Jobbar", None).unwrap());
            assert_eq!(f.s.runtime(&me.id).pid, Some(u32::MAX));
            assert!(f.s.held_inputs(&me.id).unwrap().is_empty());
        }
        let other = f.s.send_message(&me.team_id, USER, &me.name, "Räkna resdagarna").unwrap();
        f.s.conn().execute_batch("CREATE TRIGGER no_cleanup BEFORE INSERT ON runtime WHEN NEW.status='offline'
            BEGIN SELECT RAISE(ABORT, 'forced'); END;").unwrap();
        assert!(f.sup.stop(&me.team_id).is_err());
        assert!(crate::delegation::is_owner_stopped(&f.s, &me.team_id));
        f.s.conn().execute_batch("DROP TRIGGER no_cleanup").unwrap();
        if published {
            assert_eq!(f.s.running_turn(&me.id).unwrap().as_deref(), Some(std::slice::from_ref(&request.id)));
            assert_eq!(f.s.pending_inbox(&me.id).unwrap(), [other.clone()]);
        }

        // Restart before the old supervisor retries the failed part of the stop.
        let next = Supervisor::new(f.s.path().to_owned(), f._tmp.path().join("data"), "unused".into(),
            Arc::new(|_| Some(CliCommand::plain("unused"))));
        next.recover().unwrap();
        let mut s = next.store().unwrap();
        assert!(!threads::resume(&s, |_| false).unwrap().contains(&me.team_id));
        let text = "Visa returresans tidtabell";
        next.deliver_personal(&mut s, &me.team_id, text.into()).unwrap();
        let waiting = s.pending_inbox(&me.id).unwrap();
        assert!(waiting.iter().all(|m| m.id != request.id), "the saved stop was undone after restart");
        assert_eq!(waiting.len(), 2);
        assert_eq!(waiting[0].id, other.id);
        assert_eq!(waiting[1].text, text);
        assert!(s.held_inputs(&me.id).unwrap().is_empty());
    }

    #[test]
    fn recovering_a_partial_chat_stop_preserves_another_retry_and_requires_review() {
        let (mut f, me, request, at) = interrupted(true);
        assert!(f.sup.try_resume_current(&me.id, Some((RunStatus::Error, at))).unwrap());
        // The process may already have read the request. Stop was saved before queue cleanup.
        f.s.mark_delivered(&me.id, std::slice::from_ref(&request.id)).unwrap();
        crate::delegation::set_owner_stopped(&f.s, &me.team_id, true).unwrap();

        let other = threads::create(&mut f.s, &f._tmp.path().join("data"), "Annan resa", None).unwrap();
        let peer = f.s.member_by_name(&other.id, assistant::NAME).unwrap().unwrap();
        let ticket = f.s.send_message(&other.id, USER, &peer.name, "Kontrollera biljetten").unwrap();
        let ids = std::slice::from_ref(&ticket.id);
        f.s.mark_delivered(&peer.id, ids).unwrap();
        f.s.fail_turn(&peer.id, ids, recover::CUT_OFF, true).unwrap();
        let version = (RunStatus::Error, f.s.runtime(&peer.id).updated_at);
        assert!(f.sup.try_resume_current(&peer.id, Some(version)).unwrap());

        let next = Supervisor::new(f.s.path().to_owned(), f._tmp.path().join("data"), "unused".into(),
            Arc::new(|_| Some(CliCommand::plain("unused"))));
        next.recover().unwrap();
        let mut s = next.store().unwrap();
        next.launch_automatically(&me.team_id).unwrap();
        assert!(!next.is_launched(&me.team_id));
        let text = "Visa returresans tidtabell";
        next.deliver_personal(&mut s, &me.team_id, text.into()).unwrap();
        let pending = || s.pending_inbox(&me.id).unwrap().into_iter().map(|m| m.text).collect::<Vec<_>>();
        assert_eq!(pending(), [text], "reopening the chat repeated the uncertain request");
        let rt = s.runtime(&me.id);
        assert!(recover::is_private_interruption(&me.team_id, &rt));
        let retry = || next.try_resume_current(&me.id, Some((rt.status, rt.updated_at))).unwrap();
        assert!(retry());
        assert!(!retry());
        assert_eq!(pending(), [request.text.as_str(), text]);
        assert_eq!(s.held_inputs(&peer.id).unwrap(), ids);
        assert_eq!(s.pending_inbox(&peer.id).unwrap(), [ticket]);
    }

    #[test]
    fn cold_retry_does_not_override_a_newer_pause_during_preflight() {
        check_cold_retry(false);
    }

    #[test]
    fn cold_retry_does_not_accept_a_dismissed_request_during_preflight() {
        check_cold_retry(true);
    }

    #[test]
    fn cold_retry_during_another_start_respects_an_incoming_chat_stop() {
        let (f, me, request, at) = interrupted(true);
        let mut retry = f.sup.clone();
        let owner = f.sup.clone();
        let (member, chat) = (me.id.clone(), me.team_id.clone());
        let version = Some((RunStatus::Error, at));
        let key = crate::delegation::start_key(&chat);
        let before = f.s.read_meta(&key).unwrap();
        retry.resolver = Arc::new(move |_| {
            // stop() records this before waiting for the launch lock. Do just that
            // part so this same thread can deliver a second click during preflight.
            crate::delegation::set_owner_stopped(&owner.store().unwrap(), &chat, true).unwrap();
            assert!(!owner.try_resume_current(&member, version).unwrap(), "accepted the second click after Stop");
            Some(CliCommand::plain("unused"))
        });
        assert!(!retry.try_resume_current(&me.id, version).unwrap());
        assert!(crate::delegation::is_owner_stopped(&f.s, &me.team_id));
        assert!(!retry.is_launched(&me.team_id));
        assert_eq!(f.s.read_meta(&key).unwrap(), before);
        assert_eq!(f.s.held_inputs(&me.id).unwrap(), [request.id]);
        assert!(f.s.pending_inbox(&me.id).unwrap().is_empty());
    }

    fn check_cold_retry(dismiss: bool) {
        let (f, me, request, at) = interrupted(dismiss);
        let mut retry = f.sup.clone();
        let owner = f.sup.clone();
        let (member, id) = (me.id.clone(), request.id.clone());
        // The resolver runs after the first version check but before launch writes anything.
        // Make the competing choice synchronously on another connection, without a worker.
        let entered = Arc::new(AtomicBool::new(false));
        let once = entered.clone();
        retry.resolver = Arc::new(move |_| {
            if !once.swap(true, Ordering::SeqCst) {
                if dismiss {
                    assert!(owner.dismiss_interrupted(&member, at, &id).unwrap());
                } else {
                    owner.owner_stop(&member).unwrap();
                }
            }
            Some(CliCommand::plain("unused"))
        });
        assert!(!retry.is_launched(&me.team_id));
        let applied = retry.try_resume_current(&me.id, Some((RunStatus::Error, at))).unwrap();
        assert!(entered.load(Ordering::SeqCst), "the retry never reached preflight");
        let expected = if dismiss { RunStatus::Idle } else { RunStatus::Paused };
        assert_eq!(f.s.runtime(&me.id).status, expected, "the newer choice was undone");
        assert_eq!(f.s.held_inputs(&me.id).unwrap(), if dismiss { Vec::new() } else { vec![request.id] });
        assert!(f.s.pending_inbox(&me.id).unwrap().is_empty(), "a stale retry queued work");
        assert!(!applied, "a stale retry was reported as accepted");
        assert!(!retry.is_launched(&me.team_id), "a stale retry started the conversation");
    }

    #[test]
    fn stopping_the_chat_cancels_only_the_queued_retry() {
        check_chat_stop(false);
    }

    #[test]
    fn stopping_the_chat_cancels_only_the_retry_in_a_released_reservation() {
        check_chat_stop(true);
    }

    fn check_chat_stop(reserve: bool) {
        let (mut f, me, request, at) = interrupted(true);
        assert!(f.sup.try_resume_current(&me.id, Some((RunStatus::Error, at))).unwrap());
        let other = f.s.send_message(&me.team_id, USER, &me.name, "Räkna resdagarna").unwrap();
        let batch = [request.id.clone(), other.id.clone()];
        let previous = std::slice::from_ref(&request.id);
        let queued = |s: &Store| s.pending_inbox(&me.id).unwrap().into_iter().map(|m| m.id).collect::<Vec<_>>();
        assert_eq!(queued(&f.s), batch);
        assert_eq!(f.s.held_inputs(&me.id).unwrap(), previous);
        if reserve {
            f.s.reserve_argument_turn(&me.id, &batch, previous).unwrap();
            assert!(queued(&f.s).is_empty());
        }

        // Archiving stops the whole chat. The retry was accepted but no child started.
        f.sup.stop(&me.team_id).unwrap();
        if reserve {
            f.s.release_argument_turn(&me.id, &batch, previous).unwrap();
        }
        assert!(!f.sup.is_launched(&me.team_id));
        assert_eq!(f.s.runtime(&me.id).status, RunStatus::Offline);
        assert_eq!(queued(&f.s), [other.id.clone()], "only the unstarted delivery should still wait");
        assert!(f.s.held_inputs(&me.id).unwrap().is_empty());

        let next = "Visa returresans tidtabell";
        f.sup.deliver_personal(&mut f.s, &me.team_id, next.into()).unwrap();
        let waiting = f.s.pending_inbox(&me.id).unwrap();
        assert_eq!(waiting.len(), 2);
        assert_eq!(waiting[0].id, other.id);
        assert_eq!(waiting[1].text, next);
        assert_eq!(f.s.message(&request.id).unwrap().unwrap().text, request.text);
        assert!(!f.sup.is_running(&me.id));
    }

    #[test]
    fn stopping_the_chat_keeps_a_retry_out_of_a_new_start_before_release() {
        let (mut f, me, request, at) = interrupted(false);
        assert!(f.sup.try_resume_current(&me.id, Some((RunStatus::Error, at))).unwrap());
        let other = f.s.send_message(&me.team_id, USER, &me.name, "Räkna resdagarna").unwrap();
        let batch = [request.id.clone(), other.id.clone()];
        let previous = std::slice::from_ref(&request.id);
        f.s.reserve_argument_turn(&me.id, &batch, previous).unwrap();
        f.sup.stop(&me.team_id).unwrap();

        // A new launch can clear the chat's stop flag before the cancelled worker
        // notices the stop and gives back the delivery it never started.
        let next = "Visa returresans tidtabell";
        f.sup.deliver_personal(&mut f.s, &me.team_id, next.into()).unwrap();
        assert!(!crate::delegation::is_owner_stopped(&f.s, &me.team_id));
        assert!(f.s.pending_inbox(&me.id).unwrap().iter().all(|m| m.id != request.id),
            "the new start already revived the stopped retry");
        f.s.release_argument_turn(&me.id, &batch, previous).unwrap();
        let waiting = f.s.pending_inbox(&me.id).unwrap();
        assert_eq!(waiting.len(), 2);
        assert_eq!(waiting[0].id, other.id);
        assert_eq!(waiting[1].text, next);
        assert!(f.s.held_inputs(&me.id).unwrap().is_empty());
        assert!(!f.sup.is_running(&me.id));
    }

    #[test]
    fn stopping_the_chat_restores_unstarted_work_before_a_crash_without_release() {
        let (mut f, me, request, at) = interrupted(true);
        assert!(f.sup.try_resume_current(&me.id, Some((RunStatus::Error, at))).unwrap());
        let other = f.s.send_message(&me.team_id, USER, &me.name, "Räkna resdagarna").unwrap();
        let batch = [request.id.clone(), other.id.clone()];
        f.s.reserve_argument_turn(&me.id, &batch, std::slice::from_ref(&request.id)).unwrap();
        f.sup.stop(&me.team_id).unwrap();
        f.sup.stop(&me.team_id).unwrap();

        // The worker never got to release its reservation before shutdown.
        let reopened = Store::open(f.s.path()).unwrap();
        let waiting = reopened.pending_inbox(&me.id).unwrap();
        assert_eq!(waiting.len(), 1, "the fresh delivery depended on a late worker");
        assert_eq!(waiting[0].id, other.id);
        assert!(reopened.held_inputs(&me.id).unwrap().is_empty());
    }

    #[test]
    fn stopping_the_chat_without_proof_of_no_spawn_keeps_uncertain_work_for_review() {
        let (mut f, me, request, at) = interrupted(false);
        assert!(f.sup.try_resume_current(&me.id, Some((RunStatus::Error, at))).unwrap());
        // The old format after a claim, also possible before saving a PID.
        // Nothing here proves that the worker did not read the arguments.
        let ids = std::slice::from_ref(&request.id);
        f.s.mark_delivered(&me.id, ids).unwrap();
        assert_eq!(f.s.held_inputs(&me.id).unwrap(), ids);
        f.sup.stop(&me.team_id).unwrap();
        let next = "Visa returresans tidtabell";
        f.sup.deliver_personal(&mut f.s, &me.team_id, next.into()).unwrap();
        let waiting = f.s.pending_inbox(&me.id).unwrap();
        assert_eq!(waiting.len(), 1, "a new message cannot authorize an uncertain retry after Stop");
        assert_eq!(waiting[0].text, next);
        assert_eq!(f.s.held_inputs(&me.id).unwrap(), ids);
        assert!(recover::is_private_interruption(&me.team_id, &f.s.runtime(&me.id)));
    }

    #[test]
    fn stopping_the_chat_after_admission_respects_the_next_owner_choice() {
        for retry in [false, true] {
            let (mut f, me, request, at) = interrupted(true);
            assert!(f.sup.try_resume_current(&me.id, Some((RunStatus::Error, at))).unwrap());
            let other = f.s.send_message(&me.team_id, USER, &me.name, "Räkna resdagarna").unwrap();
            let batch = [request.id, other.id];
            let previous = &batch[..1];
            f.s.reserve_argument_turn(&me.id, &batch, previous).unwrap();
            assert!(!f.s.take_private_retry(&me, &batch, &AtomicBool::new(true)).unwrap());
            assert!(f.s.take_private_retry(&me, &batch, &AtomicBool::new(false)).unwrap());
            assert!(!f.s.take_private_retry(&me, &batch, &AtomicBool::new(false)).unwrap());
            f.sup.stop(&me.team_id).unwrap();
            let next = "Visa returresans tidtabell";
            f.sup.deliver_personal(&mut f.s, &me.team_id, next.into()).unwrap();
            let rt = f.s.runtime(&me.id);
            assert!(recover::is_private_interruption(&me.team_id, &rt));
            assert_eq!(f.s.held_inputs(&me.id).unwrap(), batch);
            assert_eq!(f.s.pending_inbox(&me.id).unwrap().len(), 1);
            if retry {
                assert!(f.sup.try_resume_current(&me.id, Some((rt.status, rt.updated_at))).unwrap());
            }
            // Only now does the launcher know the OS failed to create the process.
            f.s.release_argument_turn(&me.id, &batch, previous).unwrap();
            let waiting = f.s.pending_inbox(&me.id).unwrap();
            assert_eq!(waiting.len(), if retry { 3 } else { 2 });
            if retry { assert_eq!(waiting[0].id, batch[0]); }
            assert_eq!(waiting[waiting.len() - 2].id, batch[1]);
            assert_eq!(waiting.last().unwrap().text, next);
            assert_eq!(f.s.runtime(&me.id).status, RunStatus::Idle);
        }
    }

    #[test]
    fn stopping_the_chat_cannot_revoke_another_launchers_reservation() {
        let (mut f, me, request, at) = interrupted(true);
        assert!(f.sup.try_resume_current(&me.id, Some((RunStatus::Error, at))).unwrap());
        let other = f.s.send_message(&me.team_id, USER, &me.name, "Räkna resdagarna").unwrap();
        let batch = [request.id, other.id];
        f.s.reserve_argument_turn(&me.id, &batch, &batch[..1]).unwrap();
        let key = format!("private_retry:{}", me.id);
        let mut old: serde_json::Value = serde_json::from_str(&f.s.read_meta(&key).unwrap().unwrap()).unwrap();
        old["Reserved"]["launcher"] = serde_json::json!("another launch");
        f.s.set_meta(&key, &old.to_string()).unwrap();
        assert!(!f.s.take_private_retry(&me, &batch, &AtomicBool::new(false)).unwrap());
        f.sup.stop(&me.team_id).unwrap();
        assert!(f.s.pending_inbox(&me.id).unwrap().is_empty());
        assert_eq!(f.s.held_inputs(&me.id).unwrap(), batch);
        assert!(f.s.private_retry_needs_review(&me.id).unwrap());
    }

    #[test]
    fn stopping_the_chat_after_a_claim_write_failure_keeps_fresh_work() {
        let (mut f, me, request, at) = interrupted(true);
        assert!(f.sup.try_resume_current(&me.id, Some((RunStatus::Error, at))).unwrap());
        let other = f.s.send_message(&me.team_id, USER, &me.name, "Räkna resdagarna").unwrap();
        let batch = [request.id, other.id];
        f.s.reserve_argument_turn(&me.id, &batch, &batch[..1]).unwrap();
        f.s.conn().execute_batch(
            "CREATE TEMP TRIGGER fail_admission BEFORE UPDATE ON meta
             WHEN NEW.key GLOB 'private_retry:*' BEGIN SELECT RAISE(ABORT, 'no room'); END;"
        ).unwrap();
        assert!(f.s.take_private_retry(&me, &batch, &AtomicBool::new(false)).is_err());
        // The rejected write must not consume the reservation, even if the
        // worker cannot run its cleanup. Stop uses its own connection.
        f.sup.stop(&me.team_id).unwrap();
        let waiting = f.s.pending_inbox(&me.id).unwrap();
        assert_eq!(waiting.len(), 1);
        assert_eq!(waiting[0].id, batch[1]);
        assert!(f.s.held_inputs(&me.id).unwrap().is_empty());
    }

    #[test]
    fn newer_input_prevents_dismissal_even_if_the_runtime_version_has_not_changed() {
        let (mut f, me, request, at) = interrupted(false);
        let later = f.s.send_message(&me.team_id, USER, &me.name, "Kontrollera datumet också").unwrap();
        assert_eq!(f.s.runtime(&me.id).updated_at, at);
        assert!(recover::dismissible_request(&f.s, &me.id).unwrap().is_none());
        assert!(!f.sup.dismiss_interrupted(&me.id, at, &request.id).unwrap(), "lost the work that should accompany the new input");
        assert_eq!(f.s.held_inputs(&me.id).unwrap(), [request.id]);
        assert_eq!(f.s.runtime(&me.id).status, RunStatus::Error);
        let waiting = f.s.pending_inbox(&me.id).unwrap();
        assert_eq!(waiting.len(), 1);
        assert_eq!(waiting[0].id, later.id);
    }

    #[test]
    fn ending_the_retry_keeps_history_and_only_new_work_survives_restart() {
        for in_thread in [false, true] {
            let (f, me, request, at) = interrupted(in_thread);
            assert!(f.sup.dismiss_interrupted(&me.id, at, &request.id).unwrap());
            assert_eq!(f.s.runtime(&me.id).status, RunStatus::Idle);
            assert!(f.s.held_inputs(&me.id).unwrap().is_empty());
            let mut reopened = Store::open(f.s.path()).unwrap();
            let sup = Supervisor::new(f.s.path().to_owned(), f._tmp.path().join("data"), "unused".into(),
                Arc::new(|_| Some(CliCommand::plain("unused"))));
            sup.recover().unwrap();
            assert!(reopened.pending_inbox(&me.id).unwrap().is_empty());
            let next = reopened.send_message(&me.team_id, USER, &me.name, "Sammanfatta anteckningarna").unwrap();
            sup.launch_automatically(&me.team_id).unwrap();
            assert_eq!(reopened.message(&request.id).unwrap().unwrap().text, request.text);
            let waiting = reopened.pending_inbox(&me.id).unwrap();
            assert_eq!(waiting.len(), 1);
            assert_eq!(waiting[0].id, next.id);
            assert!(reopened.held_inputs(&me.id).unwrap().is_empty());
            assert!(!sup.is_running(&me.id));
        }
    }

    #[test]
    fn a_quota_retry_or_a_batch_cannot_be_ended_as_one_owner_message() {
        let (mut f, me, request, at) = interrupted(true);
        let mut ids = vec![request.id.clone()];
        limit_wait::save(&f.s, &me.id, &ids, now_ms(), false).unwrap();
        assert!(recover::dismissible_request(&f.s, &me.id).unwrap().is_none());
        assert!(!f.sup.dismiss_interrupted(&me.id, at, &request.id).unwrap());
        assert!(limit_wait::waits(&f.s, &me.id).unwrap());

        limit_wait::forget(&f.s, &me.id).unwrap();
        let other = f.s.send_message(&me.team_id, USER, &me.name, "Boka hemresan").unwrap();
        f.s.mark_delivered(&me.id, std::slice::from_ref(&other.id)).unwrap();
        ids.push(other.id);
        recover::hold(&f.s, &me.id, &ids).unwrap();
        assert!(recover::dismissible_request(&f.s, &me.id).unwrap().is_none());
        assert!(!f.sup.dismiss_interrupted(&me.id, at, &request.id).unwrap());
        assert_eq!(f.s.held_inputs(&me.id).unwrap(), ids);
    }
}

#[test]
fn an_error_that_cannot_be_logged_still_fails_the_turn() {
    let f = Fixture::new("exit 0");
    f.s.conn().execute_batch("CREATE TRIGGER no_log BEFORE INSERT ON logs
        BEGIN SELECT RAISE(ABORT, 'forced'); END;").unwrap();
    let mut error = None;
    let _ = f.sup.apply_event(&f.s, &f.team.id, &f.lead, "fixture", &AgentEvent::Error("key missing".into()),
        &AtomicBool::new(false), &mut None, &mut error, &mut false, &mut 0, &mut 0, &mut 0.0);
    assert_eq!(error.as_deref(), Some("key missing"));
}

/// The owner picks another service in the settings while the agent starts.
#[test]
fn a_conversation_with_the_old_service_is_not_saved_for_the_new_one() {
    let f = Fixture::new("exit 0");
    f.s.update_runtime(&f.lead.id, |r| r.status = RunStatus::Working).unwrap();
    let began = |id: &str| {
        let _ = f.sup.apply_event(&f.s, &f.team.id, &f.lead, "fixture", &AgentEvent::Session(id.into()),
            &AtomicBool::new(false), &mut None, &mut None, &mut false, &mut 0, &mut 0, &mut 0.0);
        f.runtime().session_id
    };
    assert_eq!(began("first").as_deref(), Some("first"));
    crate::edits::save_member(&f.s, &f.lead, &Member { provider: Provider::Codex, ..f.lead.clone() }, false).unwrap();
    assert_eq!(began("second"), None);
    // The turn ends, and the new service still has to hear what was said.
    let waits = |f: &Fixture| f.s.get_meta(&format!("account_handoff:{}", f.lead.id)).is_some();
    f.s.set_meta(&format!("account_handoff:{}", f.lead.id), "1").unwrap();
    accounts::settled(&f.s, &f.lead);
    assert!(waits(&f), "the history was not handed over");
    accounts::settled(&f.s, &f.s.member(&f.lead.id).unwrap());
    assert!(!waits(&f));
}

const ANSWER: &str = r#"{"type":"result","is_error":false,"result":"The report is ready"}"#;
/// After the answer it only shows the test that the answer has been read.
const READ: &str = r#"{"type":"system","subtype":"init","session_id":"read"}"#;

fn wait_until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn answers(f: &Fixture) -> usize {
    f.s.messages(&f.team.id, 20).unwrap().iter().filter(|m| m.to == USER && m.text == "The report is ready").count()
}

/// A development server that an agent starts and leaves keeps the agent's pipes open.
#[test]
fn a_program_that_the_agent_leaves_running_does_not_keep_the_turn_open() {
    // It reads its whole prompt first, as an agent does.
    let mut f = Fixture::new("findstr x >nul & type answer.jsonl & start /b ping -n 121 127.0.0.1");
    std::fs::write(f._tmp.path().join("answer.jsonl"), format!("{ANSWER}\n")).unwrap();
    for turn in 1..=2 {
        f.send("Write the report");
        f.sup.tick_at(now_ms()).unwrap();
        f.wait_for_workers();
        assert_eq!(answers(&f), turn, "the answer was not posted");
        assert!(!f.sup.is_running(&f.lead.id));
        let runs = f.runs();
        assert_eq!(runs.len(), turn, "the next message did not start a turn");
        assert!(runs.iter().all(|run| run.status == crate::org::RunLedgerStatus::Completed), "{runs:?}");
    }
}

/// It works in the project itself, and could otherwise commit half of the change.
#[test]
fn a_team_is_told_once_that_its_project_was_left_half_changed() {
    let mut f = Fixture::new("findstr . >>prompt.txt & type answer.jsonl");
    let (thread, _, data) = thread(&mut f);
    let change = data.join("worktrees").join(&thread.id).join(".change-1");
    std::fs::create_dir_all(&change).unwrap();
    std::fs::write(change.join("journal.json"), "{}").unwrap();
    crate::threads::changes::leave_as_it_is(&f.s, &data, &thread.id).unwrap();
    f.s.conn().execute("UPDATE teams SET project_path=?1 WHERE id=?2", [&thread.project_path, &f.team.id]).unwrap();
    let project = PathBuf::from(&thread.project_path);
    std::fs::write(project.join("answer.jsonl"), format!("{ANSWER}\n")).unwrap();
    for turn in 1..=2 {
        f.send("Write the report");
        f.sup.tick().unwrap();
        f.wait_for_workers();
        assert_eq!(answers(&f), turn, "{:?}", f.runtime().last_error);
        let given = String::from_utf8_lossy(&std::fs::read(project.join("prompt.txt")).unwrap()).into_owned();
        assert_eq!(given.matches("[Interrupted change in ").count(), 1, "turn {turn}: {given}");
    }
}

#[test]
fn an_answer_without_a_last_line_break_is_kept() {
    let mut f = Fixture::new("type answer.jsonl");
    std::fs::write(f._tmp.path().join("answer.jsonl"), ANSWER).unwrap();
    f.send("Write the report");
    f.sup.tick_at(now_ms()).unwrap();
    f.wait_for_workers();
    assert_eq!(answers(&f), 1);
}

/// Windows programs write their errors in the old code page.
#[test]
fn an_error_after_a_letter_that_is_not_utf8_is_the_one_the_owner_sees() {
    let mut f = Fixture::new("type errors.txt 1>&2 & exit 1");
    std::fs::write(f._tmp.path().join("errors.txt"), b"first\r\n\x8etkomst nekad\r\nthe real reason\r\n").unwrap();
    f.send("Work");
    f.sup.tick_at(now_ms()).unwrap();
    f.wait_for_workers();
    let error = f.runtime().last_error.unwrap();
    assert!(error.contains("the real reason"), "{error}");
}

/// A panic in the thread that reads the output leaves a turn that nobody follows.
#[test]
fn a_turn_that_nobody_follows_any_more_goes_on_after_a_moment() {
    let mut f = Fixture::new("exit 0");
    let ids = [f.send("Work").id];
    assert!(f.s.commit_turn_start(&f.lead.id, &ids, u32::MAX, "Works", None).unwrap());
    f.sup.tick_at(now_ms()).unwrap();
    assert_eq!((f.runtime().status, f.runs().len()), (RunStatus::Error, 0));
    assert_eq!(f.s.held_inputs(&f.lead.id).unwrap(), ids);
    assert!(f.s.running_turn(&f.lead.id).unwrap().is_none() && recover::waits(&f.s, &f.lead.id).unwrap());
}

/// Takes the agent's place in the run ledger, as a turn does before it begins.
fn run(f: &Fixture) -> String {
    crate::org::start_run(&f.s, crate::org::StartRun {
        team_id: f.team.id.clone(), member: "lead".into(), task_id: None, provider: "claude".into(),
        provider_session_id: None, reason: "turn".into(), head_before: None, owner_identity: None,
    }).unwrap().id
}

/// The owner went back to an older version for a while. It knows nothing of the record.
#[test]
fn a_record_that_an_older_version_worked_past_is_not_cut_off_work() {
    for worked_past in [false, true] {
        let mut f = Fixture::new("exit 0");
        let end = |f: &Fixture, id: &str|
            crate::org::finish_run(&f.s, id, crate::org::RunLedgerStatus::Completed, None, None, None, "").unwrap();
        let ids = [f.send("Work").id];
        let first = run(&f);
        assert!(f.s.commit_turn_start(&f.lead.id, &ids, u32::MAX, "Works", None).unwrap());
        end(&f, &first);
        if worked_past {
            std::thread::sleep(Duration::from_millis(20));
            let second = run(&f);
            end(&f, &second);
        }
        assert_eq!(recover::keep_lost_turn(&f.s, &f.lead, false).unwrap(), !worked_past);
        assert_eq!(f.s.held_inputs(&f.lead.id).unwrap().is_empty(), worked_past);
        assert_eq!(f.s.running_turn(&f.lead.id).unwrap(), None);
    }
}

#[test]
fn a_turn_that_has_ended_is_not_remembered_as_running() {
    for (script, stop) in [("type answer.jsonl", false), ("exit 1", false), (super::stop_tests::WAITS, true)] {
        let mut f = Fixture::new(script);
        std::fs::write(f._tmp.path().join("answer.jsonl"), ANSWER).unwrap();
        let ids = [f.send("Work").id];
        assert!(matches!(f.start(TurnTrigger::Explicit), StartResult::Started));
        if stop {
            assert_eq!(f.s.running_turn(&f.lead.id).unwrap().as_deref(), Some(&ids[..]));
            f.sup.interrupt(&f.lead.id).unwrap();
        }
        f.wait_for_workers();
        assert_eq!(f.s.running_turn(&f.lead.id).unwrap(), None, "{script}");
        // Only the owner's Stop leaves something to go on with.
        assert_eq!(f.s.held_inputs(&f.lead.id).unwrap(), if stop { ids.to_vec() } else { vec![] }, "{script}");
    }
}

/// The stop lands after the answer was read and before it is saved.
#[test]
fn a_stop_during_a_saved_answer_keeps_nothing_to_go_on_with() {
    let mut f = Fixture::new(super::stop_tests::WAITS);
    let ids = [f.send("Work").id];
    assert!(f.s.commit_turn_start(&f.lead.id, &ids, u32::MAX, "Works", None).unwrap());
    f.sup.interrupt(&f.lead.id).unwrap();
    assert_eq!(f.s.held_inputs(&f.lead.id).unwrap(), ids);
    f.s.finish_turn(&f.lead.id, "", &ids, None).unwrap();
    assert!(f.s.held_inputs(&f.lead.id).unwrap().is_empty());
}

#[test]
fn work_that_somebody_else_stops_is_not_kept() {
    let mut f = Fixture::new(super::stop_tests::WAITS);
    f.send("Work");
    assert!(matches!(f.start(TurnTrigger::Explicit), StartResult::Started));
    f.s.set_meta(&crate::control::key(&f.lead.id), "stopped_by_lead").unwrap();
    f.sup.tick_at(now_ms()).unwrap();
    assert_eq!(f.runtime().status, RunStatus::Paused);
    // Otherwise the lead could not retire it.
    assert!(f.s.held_inputs(&f.lead.id).unwrap().is_empty());
    assert_eq!(f.s.running_turn(&f.lead.id).unwrap(), None);
}

#[test]
fn anton_hears_that_a_lead_with_an_error_waits_for_the_owner() {
    use crate::{assistant, delegation};
    let mut f = Fixture::new("exit 0");
    assistant::ensure(&mut f.s, &f._tmp.path().join("data")).unwrap();
    for (n, (why, waits)) in [("Something nobody has seen", true), ("model overloaded", false)].into_iter().enumerate() {
        f.s.fail_turn(&f.lead.id, &[], why, false).unwrap();
        if !waits {
            f.send("Work");
            assert_eq!(f.sup.note_failure(&f.s, &f.lead, why, recover::Facts::default()), Some(true));
        }
        let reply = delegation::delegate(&mut f.s, &f.team.name, &format!("Write report {n}"), None).unwrap();
        assert_eq!(reply.contains("waits for the owner"), waits, "{reply}");
    }
}

/// The lead stopped a worker that waited for its next try. The record of that is still there.
#[test]
fn a_worker_that_the_lead_stopped_neither_starts_the_project_nor_hides_its_silence() {
    use crate::{assistant, delegation};
    let mut f = Fixture::new("exit 0");
    assistant::ensure(&mut f.s, &f._tmp.path().join("data")).unwrap();
    let dev = Member::new(&f.team.id, "dev", false);
    f.s.add_member(&dev).unwrap();
    delegation::delegate(&mut f.s, &f.team.name, "Write the report", None).unwrap();
    let ids = [f.s.send_message(&f.team.id, "lead", "dev", "Work").unwrap().id];
    assert!(f.s.commit_turn_start(&dev.id, &ids, u32::MAX, "Works", None).unwrap());
    f.s.fail_turn(&dev.id, &ids, "model overloaded", true).unwrap();
    assert_eq!(f.sup.note_failure(&f.s, &dev, "model overloaded", recover::Facts::default()), Some(true));
    for (state, goes_on) in [("active", true), ("stopped_by_lead", false)] {
        f.s.set_meta(&crate::control::key(&dev.id), state).unwrap();
        f.s.set_meta(&delegation::start_key(&f.team.id), "").unwrap();
        f.sup.recover().unwrap();
        assert_eq!(delegation::requested_starts(&f.s).unwrap().len(), usize::from(goes_on), "{state}");
        f.sup.inner.lock().unwrap().follow_at = None;
        f.sup.follow_overdue(&f.s, now_ms() + 4 * 3_600_000);
        let told = f.s.messages(assistant::ID, 20).unwrap().iter().any(|m| m.text.contains("har inte svarat"));
        assert_eq!(told, !goes_on, "{state}");
    }
}

/// A quick answer leaves the message in the queue, so a restart simply answers it.
#[test]
fn a_quick_answer_that_a_close_cut_off_leaves_the_question_in_the_queue() {
    for update in [false, true] {
        let mut f = Fixture::new(super::stop_tests::WAITS);
        f.sup.inner.lock().unwrap().single_voice = false;
        let question = f.send("Vad tycker du om färgen?").id;
        f.sup.trigger_quick_answer(&f.team.id);
        let deadline = Instant::now() + Duration::from_secs(20);
        while !f.sup.is_quick_answering(&f.team.id) {
            assert!(Instant::now() < deadline, "no quick answer began");
            std::thread::sleep(Duration::from_millis(5));
        }
        if update { f.sup.stop_all_for_update(None).unwrap(); }
        f.sup.stop_all_and_wait(Duration::from_secs(5));
        let sup = Supervisor::new(f._tmp.path().join("jarvis.db"), f._tmp.path().join("data"), "unused".into(), Arc::new(|_| None));
        sup.recover().unwrap();
        let waiting: Vec<_> = f.s.pending_inbox(&f.lead.id).unwrap().into_iter().map(|m| m.id).collect();
        assert_eq!((waiting, f.runtime().status), (vec![question], RunStatus::Offline), "update {update}");
        assert!(f.s.held_inputs(&f.lead.id).unwrap().is_empty());
    }
}

/// The agent has answered, and the database refuses the answer.
fn with_unsaved_answer() -> Fixture {
    let mut f = Fixture::new("type answer.jsonl");
    std::fs::write(f._tmp.path().join("answer.jsonl"), ANSWER).unwrap();
    f.s.conn().execute_batch("CREATE TRIGGER refused BEFORE INSERT ON messages WHEN NEW.sender='lead'
        BEGIN SELECT RAISE(ABORT, 'forced'); END;").unwrap();
    f.send("Write the report");
    f.sup.tick_at(now_ms()).unwrap();
    f.wait_for_workers();
    assert_eq!(answers(&f), 0);
    assert!(f.sup.ends_late(&f.lead.id) && f.s.running_turn(&f.lead.id).unwrap().is_some());
    f
}

fn accept(f: &Fixture) {
    f.s.conn().execute_batch("DROP TRIGGER refused").unwrap();
}

#[test]
fn an_answer_that_cannot_be_saved_is_saved_later_and_the_next_turn_waits_for_it() {
    let mut f = with_unsaved_answer();
    f.send("Now the next one");
    f.sup.tick_at(now_ms()).unwrap();
    assert_eq!((f.runs().len(), answers(&f)), (1, 0), "the next turn did not wait");
    assert!(f.sup.an_end_waits(Duration::ZERO) && !f.sup.an_end_waits(Duration::from_secs(3600)));
    accept(&f);
    f.sup.tick_at(now_ms()).unwrap();
    f.wait_for_workers();
    assert_eq!((f.runs().len(), answers(&f), f.runtime().turns), (2, 2, 2));
    assert!(!f.sup.an_end_waits(Duration::ZERO));
    assert_eq!(f.s.running_turn(&f.lead.id).unwrap(), None);
}

/// A thread that the main chat has given work, in the fixture's folder.
fn asked_thread(f: &mut Fixture) -> (String, Member) {
    let project = f.team.project_path.clone();
    asked_thread_in(f, &project)
}

fn asked_thread_in(f: &mut Fixture, project: &str) -> (String, Member) {
    use crate::{assistant, threads};
    let data = f._tmp.path().join("data");
    assistant::ensure(&mut f.s, &data).unwrap();
    let chat = threads::create(&mut f.s, &data, "Report", Some(project)).unwrap().id;
    let mut me = f.s.member_by_name(&chat, assistant::NAME).unwrap().unwrap();
    (me.provider, me.model, me.account_id) = (Provider::Claude, "scripted".into(), None);
    assistant::configure(&f.s, &me).unwrap();
    threads::deliver(&f.s, &chat, "the-brief", crate::delegation::REQUEST, "Write the report").unwrap();
    f.s.set_meta(&format!("thread_open:{chat}"), "[\"the-brief\"]").unwrap();
    f.sup.inner.lock().unwrap().launched.insert(chat.clone());
    (chat, me)
}

/// The thread's project is a Git folder that begins with these files.
fn asked_thread_in_git(f: &mut Fixture, files: &[(&str, &str)]) -> Member {
    let repo = f._tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    for (name, text) in files { std::fs::write(repo.join(name), text).unwrap(); }
    for args in [&["init", "-q"][..], &["add", "."], &["-c", "user.name=A", "-c", "user.email=a@example.invalid", "-c", "commit.gpgsign=false", "commit", "-qm", "first"]] {
        crate::storage::git_text(&repo, args).unwrap();
    }
    let (_, me) = asked_thread_in(f, repo.to_str().unwrap());
    assert!(me.worktree);
    me
}

fn refuse_reports(f: &Fixture) {
    f.s.conn().execute_batch("CREATE TRIGGER refused BEFORE INSERT ON messages WHEN NEW.id GLOB 'result-*'
        BEGIN SELECT RAISE(ABORT, 'forced'); END;").unwrap();
}

/// What the main chat has heard from threads and projects.
fn told_main(f: &Fixture) -> Vec<String> {
    f.s.messages(crate::assistant::ID, 20).unwrap().into_iter()
        .filter(|m| m.from == crate::delegation::RESULT).map(|m| m.text).collect()
}

#[test]
fn a_thread_that_is_archived_between_its_answer_and_its_report_is_reported_once_as_done() {
    let mut f = Fixture::with_long_instructions("type answer.jsonl");
    std::fs::write(f._tmp.path().join("answer.jsonl"), ANSWER).unwrap();
    let (chat, me) = asked_thread(&mut f);
    refuse_reports(&f);
    f.sup.tick_at(now_ms()).unwrap();
    f.wait_for_workers();
    assert!(f.sup.ends_late(&me.id));
    crate::threads::set_archived(&f.s, &chat, true).unwrap();
    assert_eq!(told_main(&f), Vec::<String>::new());
    accept(&f);
    f.sup.tick_at(now_ms()).unwrap();
    let told = told_main(&f);
    assert!(told.len() == 1 && told[0].contains("The report is ready"), "{told:?}");
}

/// The report is refused until Anton opens again, for a thread and for a project's lead.
#[test]
fn an_answer_does_not_wait_for_its_report_and_a_restart_reports_it_once() {
    use crate::{assistant, delegation, threads};
    for thread in [true, false] {
        let mut f = Fixture::with_long_instructions("type answer.jsonl");
        let data = f._tmp.path().join("data");
        std::fs::write(f._tmp.path().join("answer.jsonl"), ANSWER).unwrap();
        let (chat, me) = if thread {
            asked_thread(&mut f)
        } else {
            assistant::ensure(&mut f.s, &data).unwrap();
            f.s.send_message(&f.team.id, delegation::REQUEST, "lead", "Write the report").unwrap();
            (f.team.id.clone(), f.lead.clone())
        };
        refuse_reports(&f);
        f.sup.tick_at(now_ms()).unwrap();
        f.wait_for_workers();
        assert!(f.sup.ends_late(&me.id) && f.s.running_turn(&me.id).unwrap().is_none(), "thread {thread}");
        // The owner sees the answer in the thread. A lead's answer to Anton is only for Anton.
        let shown = || f.s.messages(&chat, 20).unwrap().iter().filter(|m| m.to == USER && m.text == "The report is ready").count();
        assert_eq!(shown(), usize::from(thread));
        f.sup.stop_all_and_wait(Duration::from_secs(5));
        accept(&f);
        for _ in 0..2 {
            let sup = Supervisor::new(f._tmp.path().join("jarvis.db"), data.clone(), "unused".into(), Arc::new(|_| None));
            sup.recover().unwrap();
            assert!(threads::resume(&f.s, |_| false).unwrap().is_empty());
            let told = told_main(&f);
            assert!(told.len() == 1 && told[0].contains("The report is ready"), "thread {thread}: {told:?}");
        }
        assert_eq!((shown(), f.s.runtime(&me.id).turns), (usize::from(thread), 1));
        assert!(f.s.unreported(&me.id).unwrap().is_none());
    }
}

/// The main chat checks a thread's work against what the app saw in its checkout. Only the turn
/// itself asks Git, so a report that had to wait for its answer or for a restart says that nobody looked.
#[test]
fn a_threads_report_comes_with_what_the_app_saw_or_says_that_it_did_not_look() {
    for case in ["at once", "the report waits", "the answer waits", "Anton closes"] {
        let mut f = Fixture::with_long_instructions("echo new>new.txt & type answer.jsonl");
        let me = asked_thread_in_git(&mut f, &[("answer.jsonl", ANSWER)]);
        match case {
            "at once" => {}
            "the answer waits" => f.s.conn().execute_batch("CREATE TRIGGER refused BEFORE INSERT ON messages WHEN NEW.recipient='user'
                BEGIN SELECT RAISE(ABORT, 'forced'); END;").unwrap(),
            _ => refuse_reports(&f),
        }
        f.sup.tick_at(now_ms()).unwrap();
        f.wait_for_workers();
        assert_eq!(f.sup.ends_late(&me.id), case != "at once", "{case}");
        if case == "Anton closes" {
            f.sup.stop_all_and_wait(Duration::from_secs(5));
            accept(&f);
            Supervisor::new(f._tmp.path().join("jarvis.db"), f._tmp.path().join("data"), "unused".into(), Arc::new(|_| None)).recover().unwrap();
        } else if case != "at once" {
            accept(&f);
            f.sup.tick_at(now_ms()).unwrap();
        }
        let told = told_main(&f);
        assert!(told.len() == 1 && told[0].contains(crate::threads::CHECKOUT) && told[0].ends_with("The report is ready"), "{case}: {told:?}");
        let looked = matches!(case, "at once" | "the report waits");
        assert_eq!((told[0].contains("?? new.txt"), told[0].contains("could not read it")), (looked, !looked), "{case}: {told:?}");
    }
}

/// The answer is saved by then, so the owner must not read that it is not.
#[test]
fn an_answer_does_not_count_as_waiting_while_git_is_slow() {
    let mut f = Fixture::with_long_instructions("(echo b)>work.txt & git config include.path ../hold.cfg & type answer.jsonl");
    let me = asked_thread_in_git(&mut f, &[("answer.jsonl", ANSWER), ("work.txt", "a\r\n"), (".gitattributes", "work.txt -text filter=hold\n")]);
    let dir = f._tmp.path().to_path_buf();
    let at = |name: &str| dir.join(name).display().to_string().replace('\\', "/");
    // Git gives a changed file of the same size to this filter, and the filter waits for the test.
    std::fs::write(dir.join("hold.sh"), format!("echo >'{}'\nn=0\nwhile [ ! -e '{}' ] && [ $n -lt 400 ]; do sleep 0.05; n=$((n+1)); done\ncat\n", at("asked"), at("go"))).unwrap();
    std::fs::write(dir.join("repo/hold.cfg"), format!("[filter \"hold\"]\n\tclean = sh '{}'\n", at("hold.sh"))).unwrap();
    f.sup.tick_at(now_ms()).unwrap();
    wait_until("Git was never asked", || dir.join("asked").exists());
    let saved = f.s.messages(&me.team_id, 20).unwrap().iter().any(|m| m.text == "The report is ready");
    let (holds_the_next, told) = (f.sup.ends_late(&me.id), f.sup.an_end_waits(Duration::ZERO));
    std::fs::write(dir.join("go"), "").unwrap();
    f.wait_for_workers();
    assert_eq!((saved, holds_the_next, told), (true, true, false));
    let told = told_main(&f);
    assert!(told.len() == 1 && told[0].contains("M work.txt"), "{told:?}");
}

/// A close has a few seconds for everything, and Git can need more than that.
#[test]
fn a_close_does_not_ask_git_about_a_finished_answer() {
    let mut f = Fixture::with_long_instructions("echo new>new.txt & type answer.jsonl & ping -n 31 127.0.0.1 >nul");
    let me = asked_thread_in_git(&mut f, &[("answer.jsonl", format!("{ANSWER}\n{READ}\n").as_str())]);
    f.sup.tick_at(now_ms()).unwrap();
    wait_until("the answer was not read", || f.s.runtime(&me.id).session_id.is_some());
    f.sup.shutdown(Duration::from_secs(5));
    f.wait_for_workers();
    let told = told_main(&f);
    assert!(told.len() == 1 && told[0].contains("could not read it") && !told[0].contains("new.txt"), "{told:?}");
    assert!(told[0].ends_with("The report is ready"));
}

#[test]
fn a_stop_or_a_close_does_not_lose_an_answer_that_is_not_saved_yet() {
    for close in [false, true] {
        let f = with_unsaved_answer();
        if close {
            accept(&f);
            f.sup.stop_all_and_wait(Duration::from_secs(5));
        } else {
            f.sup.interrupt(&f.lead.id).unwrap();
            accept(&f);
            f.sup.tick_at(now_ms()).unwrap();
        }
        assert_eq!((answers(&f), f.runtime().turns), (1, 1), "close {close}");
        assert_eq!(f.runtime().status, if close { RunStatus::Offline } else { RunStatus::Paused });
        assert!(f.s.held_inputs(&f.lead.id).unwrap().is_empty() && f.s.running_turn(&f.lead.id).unwrap().is_none());
    }
}

/// The owner can press Stop and Continue while the run is written down, before the answer is saved.
#[test]
fn the_next_turn_waits_as_soon_as_the_program_has_ended() {
    let mut f = Fixture::new("type answer.jsonl");
    std::fs::write(f._tmp.path().join("answer.jsonl"), ANSWER).unwrap();
    // As on a busy database.
    f.s.conn().execute_batch("CREATE VIEW work AS WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<4000000) SELECT i FROM n;
        CREATE TRIGGER slow BEFORE UPDATE ON org_runs WHEN NEW.status='completed' BEGIN SELECT sum(i) FROM work; END;").unwrap();
    f.send("Write the report");
    f.sup.tick_at(now_ms()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !f.sup.ends_late(&f.lead.id) {
        assert!(Instant::now() < deadline, "the turn never ended");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(f.runs()[0].status, crate::org::RunLedgerStatus::Running, "a new turn could start before this");
    assert!(!f.sup.an_end_waits(Duration::ZERO), "the owner was told too early");
    f.wait_for_workers();
    assert_eq!((answers(&f), f.sup.ends_late(&f.lead.id)), (1, false));
}

/// A turn that starts again has no end to save.
#[test]
fn a_turn_without_an_end_does_not_hold_the_next_one() {
    let mut f = Fixture::new("exit 0");
    f.send("Work");
    let inbox = f.s.pending_inbox(&f.lead.id).unwrap();
    let Ok(turn) = f.sup.admit_turn(&f.s, &f.team, &f.lead, inbox, TurnTrigger::Explicit).unwrap() else { panic!("not admitted") };
    let (_probe, mut guard) = turn.guards.unwrap();
    guard.ends = true;
    f.sup.inner.lock().unwrap().unsaved_endings.entry(f.lead.id.clone()).or_default();
    drop(guard);
    assert!(!f.sup.ends_late(&f.lead.id) && !f.sup.is_running(&f.lead.id));
}

/// The service has said that the turn is done, and its program has not ended yet.
#[test]
fn an_answer_that_is_ready_is_saved_although_a_stop_or_a_close_comes_just_after_it() {
    for close in [false, true] {
        let mut f = Fixture::new("type answer.jsonl & ping -n 31 127.0.0.1 >nul");
        std::fs::write(f._tmp.path().join("answer.jsonl"), format!("{ANSWER}\n{READ}\n")).unwrap();
        f.send("Write the report");
        f.sup.tick_at(now_ms()).unwrap();
        wait_until("the answer was not read", || f.runtime().session_id.is_some());
        if close { f.sup.stop_all() } else { f.sup.interrupt(&f.lead.id).unwrap() }
        f.wait_for_workers();
        assert_eq!((answers(&f), f.runtime().turns), (1, 1), "close {close}");
        assert_eq!(f.runtime().status, if close { RunStatus::Offline } else { RunStatus::Paused });
        assert_eq!(recover::nothing_left(&f.s, &f.runtime()), !close);
        assert_eq!(f.s.running_turn(&f.lead.id).unwrap(), None);
        let sup = Supervisor::new(f._tmp.path().join("jarvis.db"), f._tmp.path().join("data"), "unused".into(), Arc::new(|_| None));
        sup.recover().unwrap();
        assert!(f.s.held_inputs(&f.lead.id).unwrap().is_empty() && f.s.pending_inbox(&f.lead.id).unwrap().is_empty(), "close {close}");
        assert_eq!(f.runs().len(), 1);
        assert_eq!(f.runs()[0].status, crate::org::RunLedgerStatus::Completed);
    }
}

/// Otherwise the main chat hears that nobody works on its request, and gives it out again.
#[test]
fn work_that_a_close_cuts_off_is_not_reported_as_ended() {
    let mut f = Fixture::new("exit 0");
    let dev = Member::new(&f.team.id, "dev", false);
    f.s.add_member(&dev).unwrap();
    let ids = [f.s.send_message(&f.team.id, "lead", "dev", "Build it").unwrap().id];
    assert!(f.s.commit_turn_start(&dev.id, &ids, u32::MAX, "Works", None).unwrap());
    let rests = |f: &Fixture| f.sup.team_rests(&f.s, &f.team.id, Some(&f.lead.id)).unwrap();
    assert!(!f.sup.is_running(&dev.id) && !rests(&f));
    f.s.finish_turn(&dev.id, "", &ids, None).unwrap();
    assert!(rests(&f));
}

/// The turn is done, and another program held the database when its run was to be closed.
fn with_late_run() -> (Fixture, rusqlite::Connection) {
    let mut f = Fixture::new("exit 0");
    let run = crate::org::start_run(&f.s, crate::org::StartRun {
        team_id: f.team.id.clone(), member: f.lead.name.clone(), task_id: None, provider: "claude".into(), provider_session_id: None,
        reason: "turn".into(), head_before: None, owner_identity: current_process_identity(),
    }).unwrap();
    let mut guard = RunReservation::new(f.s.path().to_owned(), f.team.id.clone(), f.lead.name.clone(), run.id, Some(f.sup.inner.clone()));
    let writer = rusqlite::Connection::open(f.s.path()).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    let limit = f.s.wait_at_most(Some(Duration::ZERO));
    assert!(guard.finish_or_recover(&f.s, crate::org::RunLedgerStatus::Completed, Some(0), None, None, "done").is_err());
    f.s.wait_at_most(limit);
    drop(guard);
    assert_eq!(f.runs()[0].status, crate::org::RunLedgerStatus::Running);
    (f, writer)
}

/// Its run says that the work was done as soon as the database is free, both while Anton goes on and
/// when he closes.
#[test]
fn a_finished_run_that_met_a_busy_database_is_closed_as_finished() {
    for closes in [false, true] {
        let (f, writer) = with_late_run();
        writer.execute_batch("ROLLBACK").unwrap();
        if closes { f.sup.shutdown(Duration::from_secs(60)); } else { f.sup.tick_at(now_ms()).unwrap(); }
        assert_eq!((f.runs()[0].status, f.runs()[0].summary.as_str()), (crate::org::RunLedgerStatus::Completed, "done"), "closing: {closes}");
    }
}

/// Anton can close while a pass tries to close a run. The run is in line until it is closed, so the
/// close sees it. A pass does not wait long for it either.
#[test]
fn a_run_stays_in_line_until_it_is_closed() {
    let (f, writer) = with_late_run();
    let waits = || !f.sup.inner.lock().unwrap().pending_run_closes.is_empty();
    let start = Instant::now();
    f.sup.close_late_runs(Some(crate::store::CLICK_WAIT));
    assert!(waits() && start.elapsed() < Duration::from_secs(5), "a pass waited {:?}", start.elapsed());
    let sup = f.sup.clone();
    let closing = std::thread::spawn(move || sup.close_late_runs(None));
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        writer.execute_batch("ROLLBACK").unwrap();
    });
    let until = Instant::now() + Duration::from_secs(30);
    loop {
        // In this order: what is not in line any more must be closed already.
        let (waits, status) = (waits(), f.runs()[0].status);
        assert!(waits || status == crate::org::RunLedgerStatus::Completed, "nobody would have waited for the run");
        if !waits { break; }
        assert!(Instant::now() < until, "the run was never closed");
        std::thread::sleep(Duration::from_millis(5));
    }
    release.join().unwrap();
    closing.join().unwrap();
}

#[test]
fn a_late_answer_is_saved_before_a_close_waits_for_the_workers() {
    let f = with_unsaved_answer();
    accept(&f);
    let (tell, seen) = std::sync::mpsc::channel();
    let (db, team) = (f.s.path().to_owned(), f.team.id.clone());
    f.sup.spawn_worker(move || {
        let s = Store::open(&db).unwrap();
        let until = Instant::now() + Duration::from_secs(20);
        let saved = || s.messages(&team, 20).unwrap().iter().any(|m| m.text == "The report is ready");
        while !saved() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        tell.send(saved()).unwrap();
    });
    f.sup.shutdown(Duration::from_secs(60));
    assert!(seen.recv().unwrap(), "a worker that does not end can cost the owner the answer");
}

/// The worker that saves it can wait longer for Git than a close waits for other work.
#[test]
fn a_close_gives_an_answer_that_is_being_saved_all_the_time_there_is() {
    let f = Fixture::new("exit 0");
    f.sup.inner.lock().unwrap().unsaved_endings.entry(f.lead.id.clone()).or_default();
    let (sup, lead) = (f.sup.clone(), f.lead.id.clone());
    let saving = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(500));
        sup.inner.lock().unwrap().unsaved_endings.remove(&lead);
    });
    let start = Instant::now();
    f.sup.finish_shutdown(Vec::new(), Duration::ZERO, start + Duration::from_secs(60));
    assert!(!f.sup.ends_late(&f.lead.id), "Anton was gone before the answer was saved");
    assert!(start.elapsed() < Duration::from_secs(40), "it waited for more than the answer");
    saving.join().unwrap();
}

/// The words of the answer are lost, because there is nowhere to save them. The turn is still on
/// record as running, so the owner's message comes back at the next start.
#[test]
fn a_close_does_not_wait_for_a_database_that_is_never_free_and_the_message_comes_back() {
    let f = with_unsaved_answer();
    let asked = f.s.running_turn(&f.lead.id).unwrap().unwrap();
    accept(&f);
    let writer = rusqlite::Connection::open(f.s.path()).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    let start = Instant::now();
    f.sup.finish_shutdown(f.sup.end_all_turns(), Duration::from_secs(60), start + Duration::from_secs(1));
    // The answer and each stop could wait 15 seconds of their own before.
    assert!(start.elapsed() < Duration::from_secs(10), "closing took {:?}", start.elapsed());
    writer.execute_batch("ROLLBACK").unwrap();

    let sup = Supervisor::new(f._tmp.path().join("jarvis.db"), f._tmp.path().join("data"), "unused".into(), Arc::new(|_| None));
    sup.recover().unwrap();
    assert_eq!(answers(&f), 0);
    let mut back = f.s.held_inputs(&f.lead.id).unwrap();
    back.extend(f.s.pending_inbox(&f.lead.id).unwrap().into_iter().map(|m| m.id));
    assert_eq!(back, asked);
}

#[test]
fn going_on_while_the_answer_is_being_saved_does_the_work_once() {
    let f = with_unsaved_answer();
    f.sup.interrupt(&f.lead.id).unwrap();
    f.sup.resume(&f.lead.id).unwrap();
    assert_eq!(f.s.pending_inbox(&f.lead.id).unwrap().len(), 1);
    accept(&f);
    for _ in 0..2 {
        f.sup.tick_at(now_ms()).unwrap();
        f.wait_for_workers();
    }
    assert_eq!((f.runs().len(), answers(&f), f.runtime().status), (1, 1, RunStatus::Idle));
    assert!(f.s.held_inputs(&f.lead.id).unwrap().is_empty());
}

fn failed(f: &Fixture, ids: &[String]) -> endings::Ending {
    endings::Ending {
        member: f.lead.clone(), run: "an-earlier-run".into(), ids: ids.to_vec(), tries: 0,
        how: endings::How::Failed { error: "late".into(), partial: true, tell: None, saved: false },
    }
}

#[test]
fn a_late_end_leaves_a_newer_turn_on_the_same_messages_alone() {
    let mut f = Fixture::new("exit 0");
    let ids = [f.send("Work").id];
    run(&f);
    assert!(f.s.commit_turn_start(&f.lead.id, &ids, u32::MAX, "Works", None).unwrap());
    assert!(f.sup.end_turn(&f.s, failed(&f, &ids)));
    f.s.finish_turn(&f.lead.id, "an-earlier-run", &ids, None).unwrap();
    let rt = f.runtime();
    assert!(rt.status.is_busy() && rt.last_error.is_none(), "{rt:?}");
    assert_eq!(f.s.running_turn(&f.lead.id).unwrap().as_deref(), Some(&ids[..]));
}

#[test]
fn the_next_turn_waits_from_the_first_try_to_save_an_end() {
    let f = Fixture::new("exit 0");
    let (sup, st, end) = (f.sup.clone(), f.sup.store().unwrap(), failed(&f, &[]));
    f.s.conn().execute_batch("BEGIN IMMEDIATE").unwrap();
    let saving = std::thread::spawn(move || sup.end_turn(&st, end));
    // Far less than the time that a write waits for a busy database.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !f.sup.ends_late(&f.lead.id) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    let waits = f.sup.ends_late(&f.lead.id);
    f.s.conn().execute_batch("COMMIT").unwrap();
    assert!(saving.join().unwrap() && waits);
    assert!(!f.sup.ends_late(&f.lead.id));
}

#[test]
fn a_record_of_a_running_turn_in_another_form_does_not_stop_the_team() {
    let f = Fixture::new("exit 0");
    let key = format!("running_turn:{}", f.lead.id);
    f.s.set_meta(&key, r#"["one","two"]"#).unwrap();
    assert_eq!(f.s.running_turn(&f.lead.id).unwrap(), Some(vec!["one".to_string(), "two".to_string()]));
    f.s.set_meta(&key, "cut o").unwrap();
    assert_eq!(f.s.running_turn(&f.lead.id).unwrap(), None);
}

#[test]
fn an_answer_that_can_never_be_saved_does_not_hold_the_agent_for_ever() {
    let f = with_unsaved_answer();
    for _ in 0..15 {
        // Not one tick more, or a slow computer comes to the next try.
        if !f.sup.ends_late(&f.lead.id) { break; }
        f.sup.tick_at(now_ms()).unwrap();
    }
    assert!(!f.sup.ends_late(&f.lead.id));
    // The owner can try again.
    assert_eq!((f.runtime().status, f.s.held_inputs(&f.lead.id).unwrap().len()), (RunStatus::Error, 1));
}

#[test]
fn an_error_that_cannot_be_saved_keeps_its_reason_and_the_message() {
    let mut f = Fixture::new("exit 1");
    let ids = [f.send("Work").id];
    f.s.conn().execute_batch("CREATE TRIGGER refused BEFORE UPDATE ON runtime WHEN NEW.status='error'
        BEGIN SELECT RAISE(ABORT, 'forced'); END;").unwrap();
    f.sup.tick_at(now_ms()).unwrap();
    f.wait_for_workers();
    assert!(f.sup.ends_late(&f.lead.id));
    accept(&f);
    f.sup.tick_at(now_ms()).unwrap();
    let rt = f.runtime();
    assert!(rt.status == RunStatus::Error && rt.last_error.as_deref().is_some_and(|why| why.contains("kod 1")), "{rt:?}");
    let waiting: Vec<_> = f.s.pending_inbox(&f.lead.id).unwrap().into_iter().map(|m| m.id).collect();
    assert_eq!((waiting, f.runs().len()), (ids.to_vec(), 1));
}

#[test]
fn an_agent_that_a_full_disk_stopped_goes_on_when_there_is_room_again() {
    const MIN: i64 = 60_000;
    let mut f = Fixture::new("type full.txt 1>&2 & exit 1");
    std::fs::write(f._tmp.path().join("full.txt"), "There is not enough space on the disk. (os error 112)\n").unwrap();
    let free = |gb| f.sup.inner.lock().unwrap().free_gb = Some(gb);
    free(0.1);
    f.s.send_message(&f.team.id, USER, "lead", "Write the report").unwrap();
    let later = |ms| {
        f.sup.tick_at(now_ms() + ms).unwrap();
        f.wait_for_workers();
    };
    for wait in [0, 5_000, 20 * MIN] {
        later(wait);
    }
    assert_eq!(f.runs().len(), 1, "it tried again on a full disk");
    // A small disk may never have that much room, so it does not wait for ever.
    later(61 * MIN);
    later(20 * MIN);
    assert_eq!(f.runs().len(), 2);
    let told = || f.s.messages(&f.team.id, 50).unwrap().into_iter()
        .filter(|m| m.to == USER).map(|m| m.text).collect::<Vec<_>>();
    assert!(told().len() == 1 && told()[0].starts_with("Disken D: är nästan full") && told()[0].contains("minst 2 GB"), "{:?}", told());
    free(10.0);
    later(MIN);
    assert_eq!(f.runs().len(), 3, "it did not go on");
    // Something else fills the disk each time.
    for hour in 2..10 {
        later(hour * 60 * MIN);
    }
    assert_eq!(f.runs().len(), 6);
    assert!(told().len() == 2 && told()[1].contains("Försök igen"), "{:?}", told());
}

#[test]
fn a_disk_that_stays_full_gets_a_few_tries_and_is_then_only_waited_for() {
    const HOUR: i64 = 3_600_000;
    let mut f = Fixture::new("type full.txt 1>&2 & exit 1");
    std::fs::write(f._tmp.path().join("full.txt"), "There is not enough space on the disk. (os error 112)\n").unwrap();
    f.sup.inner.lock().unwrap().free_gb = Some(0.1);
    f.send("Write the report");
    let later = |hours| {
        f.sup.tick_at(now_ms() + hours * HOUR).unwrap();
        f.wait_for_workers();
    };
    (0..12).for_each(|hour| later(2 * hour));
    assert_eq!(f.runs().len(), 5);
    let rt = f.runtime();
    assert!(rt.last_error.as_deref().is_some_and(recover::goes_on_by_itself), "{rt:?}");
    f.sup.inner.lock().unwrap().free_gb = Some(10.0);
    later(24);
    assert_eq!(f.runs().len(), 6, "it did not go on when there was room");
}

/// A good turn of another agent on the same service says nothing about the disk.
#[test]
fn a_full_disk_is_told_once_while_other_agents_go_on() {
    let mut f = Fixture::new("if exist ok.txt (type answer.jsonl) else (type full.txt 1>&2 & exit 1)");
    std::fs::write(f._tmp.path().join("full.txt"), "There is not enough space on the disk. (os error 112)\n").unwrap();
    f.sup.inner.lock().unwrap().free_gb = Some(0.1);
    let folder = f._tmp.path().join("other");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("ok.txt"), "").unwrap();
    std::fs::write(folder.join("answer.jsonl"), ANSWER).unwrap();
    let other = Team { id: new_id(), name: "Other".into(), project_path: folder.display().to_string(), ..f.team.clone() };
    f.s.create_team(&other, &[Member::new(&other.id, "lead", true)]).unwrap();
    f.sup.inner.lock().unwrap().launched.insert(other.id.clone());
    f.send("Write the report");
    let tick = || {
        f.sup.tick_at(now_ms()).unwrap();
        f.wait_for_workers();
    };
    tick();
    tick();
    let mut s = f.sup.store().unwrap();
    for turn in 1..=3 {
        s.send_message(&other.id, USER, "lead", "Hello").unwrap();
        tick();
        tick();
        assert_eq!(crate::org::list_runs_for_team(&s, &other.id, 10).unwrap().len(), turn);
    }
    assert!(s.messages(&other.id, 20).unwrap().iter().any(|m| m.text == "The report is ready"));
    assert_eq!(f.runtime().status, RunStatus::Error);
    let told = s.messages(&f.team.id, 50).unwrap().into_iter().filter(|m| m.to == USER).count();
    assert_eq!(told, 1);
}

#[test]
fn a_conversation_that_could_not_be_saved_at_first_is_saved_when_the_turn_ends() {
    let mut f = Fixture::new("type answer.jsonl");
    std::fs::write(f._tmp.path().join("answer.jsonl"), format!("{}\n{}\n{ANSWER}\n",
        r#"{"type":"system","subtype":"init","session_id":"the-conversation"}"#,
        r#"{"type":"assistant","message":{"content":[{"type":"text","text":"I begin"}]}}"#)).unwrap();
    // Refused until the agent has said something.
    f.s.conn().execute_batch("CREATE TRIGGER refused BEFORE UPDATE ON runtime
        WHEN NEW.session_id IS NOT NULL AND NOT EXISTS(SELECT 1 FROM logs WHERE text='I begin')
        BEGIN SELECT RAISE(ABORT, 'forced'); END;").unwrap();
    f.send("Write the report");
    f.sup.tick_at(now_ms()).unwrap();
    f.wait_for_workers();
    assert_eq!((answers(&f), f.runtime().session_id.as_deref()), (1, Some("the-conversation")));
}

#[test]
fn log_lines_are_kept_while_the_disk_is_full() {
    let f = Fixture::new("exit 0");
    let st = f.sup.store().unwrap();
    let log = |text: &str| f.sup.log_line(&st, &f.team.id, "lead", LogKind::Text, text);
    // The database may not grow.
    st.conn().execute_batch("PRAGMA max_page_count=1").unwrap();
    for line in 0..40 {
        let _ = log(&format!("{line} {}", "x".repeat(8_000)));
    }
    assert!(!f.sup.inner.lock().unwrap().late_logs.is_empty(), "the disk was not full");
    st.conn().execute_batch("PRAGMA max_page_count=1000000").unwrap();
    log("40 last").unwrap();
    let logged: Vec<_> = f.s.logs_since(&f.team.id, 0, 100).unwrap().into_iter()
        .map(|l| l.text.split(' ').next().unwrap().to_owned()).collect();
    assert_eq!(logged, (0..=40).map(|line| line.to_string()).collect::<Vec<_>>());
}

#[test]
fn an_agent_does_not_wait_for_a_busy_database_with_every_line_it_writes() {
    let f = Fixture::new("exit 0");
    let st = f.sup.store().unwrap();
    f.s.conn().execute_batch("BEGIN IMMEDIATE").unwrap();
    let start = Instant::now();
    for line in 0..20 {
        // Only the first one waits, for 15 seconds at most.
        let _ = f.sup.apply_event(&st, &f.team.id, &f.lead, "fixture", &AgentEvent::Text(format!("line {line}")),
            &AtomicBool::new(false), &mut None, &mut None, &mut false, &mut 0, &mut 0, &mut 0.0);
        assert!(start.elapsed() < Duration::from_secs(45), "line {line} waited too");
    }
    f.s.conn().execute_batch("COMMIT").unwrap();
    f.sup.tick_at(now_ms()).unwrap();
    let logged: Vec<_> = f.s.logs_since(&f.team.id, 0, 100).unwrap().into_iter()
        .filter(|l| l.kind == LogKind::Text).map(|l| l.text).collect();
    assert_eq!(logged, (0..20).map(|line| format!("line {line}")).collect::<Vec<_>>());
}
