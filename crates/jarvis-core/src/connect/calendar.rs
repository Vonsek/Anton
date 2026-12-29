//! The owner's calendar, read from an iCal feed. Time zones and repeating events follow the
//! `calcard` library. Every time is shown in the computer's own time zone.

use super::agent;
use anyhow::{anyhow, bail, Result};
use calcard::common::timezone::Tz;
use calcard::icalendar::dates::TimeOrDelta;
use calcard::icalendar::{ICalendar, ICalendarComponent, ICalendarComponentType, ICalendarParameter, ICalendarParameterName, ICalendarProperty};
use calcard::icalendar::{ICalendarStatus, ICalendarValue};
use calcard::{Entry, Parser};
use chrono::{Datelike, Duration, NaiveDateTime, TimeZone, Timelike};
use std::collections::BTreeMap;

/// Occurrences counted for one repeating event. A daily event since 1980 has fewer.
const OCCURRENCES: usize = 20_000;

#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub start: String,
    pub summary: String,
}

/// Events from an iCal feed that are going on now or start within `days` days.
pub fn calendar(ics_url: &str, days: i64) -> Result<Vec<Event>> {
    if ics_url.trim().is_empty() {
        bail!("Ingen kalender kopplad (Inställningar › Kopplingar)");
    }
    let url = ics_url.trim().replacen("webcal://", "https://", 1);
    let text = agent().get(&url).call().map_err(|e| anyhow!("Kalender: {e}"))?.into_string()?;
    let now = chrono::Local::now().naive_local();
    events(&text, now, now + Duration::days(days.clamp(0, 366)), &chrono::Local)
}

fn events(text: &str, from: NaiveDateTime, to: NaiveDateTime, here: &impl TimeZone) -> Result<Vec<Event>> {
    let mut parser = Parser::new(text);
    let (mut found, mut any) = (Vec::new(), false);
    loop {
        match parser.entry() {
            Entry::ICalendar(calendar) => {
                any = true;
                for mut one in by_event(calendar) {
                    repeat_on_its_own_clock(&mut one, here);
                    upcoming(&one, from, to, here, &mut found);
                }
            }
            Entry::Eof => break,
            _ => {}
        }
    }
    if !any {
        bail!("Kalender: adressen gav ingen kalender");
    }
    found.sort_by_key(|(at, _)| *at);
    Ok(found.into_iter().map(|(_, event)| event).collect())
}

/// One calendar per event with its time zones. A changed occurrence is matched to its event only
/// by time, so events must not share a calendar.
fn by_event(calendar: ICalendar) -> Vec<ICalendar> {
    let mut zones: Vec<ICalendarComponent> = Vec::new();
    for zone in calendar.timezones() {
        let at = zones.len();
        zones.push(zone.clone());
        zones[at].component_ids.clear();
        for part in zone.component_ids.iter().filter_map(|id| calendar.component_by_id(*id)) {
            let id = zones.len() as u32;
            zones[at].component_ids.push(id);
            zones.push(part.clone());
        }
    }
    let mut groups: BTreeMap<String, Vec<ICalendarComponent>> = BTreeMap::new();
    for (n, mut event) in calendar.components.into_iter().enumerate() {
        if event.component_type != ICalendarComponentType::VEvent {
            continue;
        }
        let key = event.uid().map_or_else(|| format!("\0{n}"), str::to_owned);
        // A changed occurrence often has a higher number than its event, and must still replace it.
        event.entries.retain(|e| e.name != ICalendarProperty::Sequence);
        event.component_ids.clear();
        groups.entry(key).or_default().push(event);
    }
    groups.into_values().map(|events| ICalendar { components: zones.iter().cloned().chain(events).collect() }).collect()
}

/// The library repeats an event on its own clock, without a zone. It would take a start in UTC for
/// a time here. It would also compare a last time in UTC with that clock, and lose the last one.
fn repeat_on_its_own_clock(calendar: &mut ICalendar, here: &impl TimeZone) {
    let zones = calendar.build_owned_tz_resolver().with_default(Tz::Floating);
    for event in &mut calendar.components {
        if event.component_type != ICalendarComponentType::VEvent || event.property(&ICalendarProperty::Rrule).is_none() {
            continue;
        }
        for start in event.entries.iter_mut().filter(|e| e.name == ICalendarProperty::Dtstart) {
            if let Some(ICalendarValue::PartialDateTime(at)) = start.values.first_mut() {
                if at.has_time() && at.tz_hour == Some(0) && at.tz_minute.unwrap_or(0) == 0 {
                    (at.tz_hour, at.tz_minute, at.tz_minus) = (None, None, false);
                    start.params.retain(|p| p.name != ICalendarParameterName::Tzid);
                    start.params.push(ICalendarParameter::tzid("UTC".to_owned()));
                }
            }
        }
        let Some(start) = event.property(&ICalendarProperty::Dtstart) else { continue };
        if matches!(start.values.first(), Some(ICalendarValue::PartialDateTime(at)) if at.has_zone() || !at.has_time()) {
            continue;
        }
        let zone = start.tz_id().map(|name| zones.resolve_or_default(Some(name)));
        for value in event.entries.iter_mut().filter(|e| e.name == ICalendarProperty::Rrule).flat_map(|e| &mut e.values) {
            let ICalendarValue::RecurrenceRule(rule) = value else { continue };
            let Some(until) = rule.until.as_mut().filter(|until| until.has_zone()) else { continue };
            let Some(last) = until.to_date_time().and_then(|at| at.to_date_time_with_tz(Tz::UTC)) else { continue };
            let last = match zone {
                Some(zone) if !matches!(zone, Tz::Floating) => last.with_timezone(&zone).naive_local(),
                _ => last.with_timezone(here).naive_local(),
            };
            until.year = u16::try_from(last.year()).ok();
            (until.month, until.day) = (Some(last.month() as u8), Some(last.day() as u8));
            (until.hour, until.minute, until.second) = (Some(last.hour() as u8), Some(last.minute() as u8), Some(last.second() as u8));
            (until.tz_hour, until.tz_minute, until.tz_minus) = (None, None, false);
        }
    }
}

fn upcoming(calendar: &ICalendar, from: NaiveDateTime, to: NaiveDateTime, here: &impl TimeZone, found: &mut Vec<(NaiveDateTime, Event)>) {
    // An event without a time zone means the time on the owner's own clock.
    let local = |at: chrono::DateTime<Tz>| match at.timezone() {
        Tz::Floating => at.naive_local(),
        _ => at.with_timezone(here).naive_local(),
    };
    for date in calendar.expand_dates(Tz::Floating, OCCURRENCES).events {
        let Some(event) = calendar.component_by_id(date.comp_id) else { continue };
        if event.status() == Some(&ICalendarStatus::Cancelled) {
            continue;
        }
        let whole_day = matches!(event.property(&ICalendarProperty::Dtstart).and_then(|e| e.values.first()),
            Some(ICalendarValue::PartialDateTime(at)) if !at.has_time());
        let start = local(date.start);
        let mut end = match date.end {
            TimeOrDelta::Time(end) => local(end),
            TimeOrDelta::Delta(length) => start + length,
        };
        if whole_day {
            end = end.max(start + Duration::days(1));
        }
        if start > to || (end <= from && start < from) {
            continue;
        }
        let summary = event.property(&ICalendarProperty::Summary).and_then(|e| e.values.first()).and_then(ICalendarValue::as_text);
        let Some(summary) = summary else { continue };
        let shown = start.format(if whole_day { "%a %d %b" } else { "%a %d %b %H:%M" }).to_string();
        found.push((start, Event { start: shown, summary: summary.trim().to_owned() }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is shown at `now` in Stockholm for the next `days` days.
    fn at(now: &str, days: i64, body: &str) -> Vec<String> {
        let ics = format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{}\r\nEND:VCALENDAR\r\n", body.trim().replace('\n', "\r\n"));
        let now = NaiveDateTime::parse_from_str(now, "%Y-%m-%d %H:%M").unwrap();
        let here: Tz = "Europe/Stockholm".parse().unwrap();
        events(&ics, now, now + Duration::days(days), &here).unwrap().into_iter().map(|e| format!("{} {}", e.start, e.summary)).collect()
    }

    #[test]
    fn times_are_shown_on_the_owners_clock() {
        let shown = at("2026-12-16 08:00", 7, "BEGIN:VEVENT\nUID:1\nDTSTART:20261216T150000Z\nSUMMARY:Möte med\n  Anna\\, Bo\nEND:VEVENT
BEGIN:VEVENT\nUID:2\nDTSTART;TZID=America/New_York:20261217T090000\nSUMMARY:New York\nEND:VEVENT
BEGIN:VEVENT\nUID:3\nDTSTART:20261218T100000\nSUMMARY:Här\nEND:VEVENT
BEGIN:VEVENT\nUID:4\nDTSTART;VALUE=DATE:20270301\nSUMMARY:Långt bort\nEND:VEVENT");
        assert_eq!(shown, ["Wed 16 Dec 16:00 Möte med Anna, Bo", "Thu 17 Dec 15:00 New York", "Fri 18 Dec 10:00 Här"]);
    }

    #[test]
    fn outlook_time_zone_names_are_understood() {
        let shown = at("2026-07-01 08:00", 1, "BEGIN:VTIMEZONE\nTZID:Pacific Standard Time\nBEGIN:STANDARD\nDTSTART:16010101T020000\nTZOFFSETFROM:-0700\nTZOFFSETTO:-0800\nRRULE:FREQ=YEARLY;BYDAY=1SU;BYMONTH=11\nEND:STANDARD\nBEGIN:DAYLIGHT\nDTSTART:16010101T020000\nTZOFFSETFROM:-0800\nTZOFFSETTO:-0700\nRRULE:FREQ=YEARLY;BYDAY=2SU;BYMONTH=3\nEND:DAYLIGHT\nEND:VTIMEZONE
BEGIN:VEVENT\nUID:1\nDTSTART;TZID=Pacific Standard Time:20260701T090000\nSUMMARY:Seattle\nEND:VEVENT");
        assert_eq!(shown, ["Wed 01 Jul 18:00 Seattle"]);
    }

    #[test]
    fn a_whole_day_and_an_event_that_has_started_stay_until_they_end() {
        let body = "BEGIN:VEVENT\nUID:1\nDTSTART;VALUE=DATE:20261216\nSUMMARY:Födelsedag\nEND:VEVENT
BEGIN:VEVENT\nUID:2\nDTSTART:20261216T170000Z\nDTEND:20261216T190000Z\nSUMMARY:Middag\nEND:VEVENT
BEGIN:VEVENT\nUID:3\nDTSTART:20261216T080000Z\nDTEND:20261216T090000Z\nSUMMARY:Förbi\nEND:VEVENT";
        assert_eq!(at("2026-12-16 19:00", 1, body), ["Wed 16 Dec Födelsedag", "Wed 16 Dec 18:00 Middag"]);
        assert!(at("2026-12-17 00:00", 1, body).is_empty());
    }

    #[test]
    fn repeating_events_keep_their_local_time_and_their_exceptions() {
        // Every Tuesday at 09:00 in Stockholm since 2020. One is removed, one is moved and one is
        // cancelled, and another event at the same time must not take the moved one.
        let body = "BEGIN:VEVENT\nUID:week\nSEQUENCE:0\nDTSTART;TZID=Europe/Stockholm:20200107T090000\nDTEND;TZID=Europe/Stockholm:20200107T100000\nRRULE:FREQ=WEEKLY;BYDAY=TU\nEXDATE;TZID=Europe/Stockholm:20261020T090000\nSUMMARY:Planering\nEND:VEVENT
BEGIN:VEVENT\nUID:week\nSEQUENCE:3\nRECURRENCE-ID;TZID=Europe/Stockholm:20261027T090000\nDTSTART;TZID=Europe/Stockholm:20261028T130000\nDTEND;TZID=Europe/Stockholm:20261028T140000\nSUMMARY:Planering flyttad\nEND:VEVENT
BEGIN:VEVENT\nUID:week\nRECURRENCE-ID:20261103T080000Z\nDTSTART;TZID=Europe/Stockholm:20261103T090000\nSTATUS:CANCELLED\nSUMMARY:Planering\nEND:VEVENT
BEGIN:VEVENT\nUID:other\nDTSTART;TZID=Europe/Stockholm:20261013T090000\nRRULE:FREQ=WEEKLY;COUNT=3\nSUMMARY:Annat\nEND:VEVENT";
        assert_eq!(at("2026-10-12 08:00", 30, body), [
            "Tue 13 Oct 09:00 Annat", "Tue 13 Oct 09:00 Planering", "Tue 20 Oct 09:00 Annat", "Tue 27 Oct 09:00 Annat",
            "Wed 28 Oct 13:00 Planering flyttad", "Tue 10 Nov 09:00 Planering",
        ]);
    }

    #[test]
    fn the_last_time_of_a_repeating_event_is_shown() {
        let event = |start: &str, until: &str| format!("BEGIN:VEVENT\nUID:1\nDTSTART{start}\nRRULE:FREQ=WEEKLY;UNTIL={until}\nSUMMARY:Möte\nEND:VEVENT");
        let shown = |body: &str| at("2026-12-07 00:00", 21, body);
        let both = ["Tue 08 Dec 09:00 Möte", "Tue 15 Dec 09:00 Möte"];
        assert_eq!(shown(&event(";TZID=Europe/Stockholm:20261208T090000", "20261215T080000Z")), both);
        assert_eq!(shown(&event(";TZID=Europe/Stockholm:20261208T090000", "20261215T075959Z")), both[..1]);
        // The first time is also the last.
        assert_eq!(shown(&event(";TZID=Europe/Stockholm:20261208T090000", "20261208T080000Z")), both[..1]);
        // Without a zone, in UTC, and west of UTC.
        assert_eq!(shown(&event(":20261208T090000", "20261215T080000Z")), both);
        assert_eq!(shown(&event(":20261208T080000Z", "20261215T080000Z")), both);
        assert_eq!(shown(&event(";TZID=America/New_York:20261208T030000", "20261215T080000Z")), both);
        assert_eq!(shown(&event(";TZID=America/New_York:20261208T030000", "20261215T075959Z")), both[..1]);
    }

    #[test]
    fn a_page_that_is_not_a_calendar_is_an_error() {
        let now = NaiveDateTime::default();
        assert!(events("<html>Sign in</html>", now, now, &chrono::Utc).is_err());
        assert!(at("2026-12-16 08:00", 7, "X-WR-CALNAME:Tom").is_empty());
    }
}
