use chrono::{Local, NaiveDate, NaiveTime, TimeZone, Timelike, Utc};
use gtk4 as gtk;
use gtk4::prelude::*;
use timetracker_core::parse_hm_flexible;

pub fn ts_to_hm(ts: i64) -> String {
    Utc.timestamp_opt(ts, 0)
        .single()
        .map(|u| u.with_timezone(&Local).format("%H:%M").to_string())
        .unwrap_or_default()
}

pub fn ts_to_local_hour(ts: i64) -> f64 {
    let dt = Utc
        .timestamp_opt(ts, 0)
        .single()
        .map(|u| u.with_timezone(&Local))
        .unwrap_or_else(Local::now);
    dt.hour() as f64 + dt.minute() as f64 / 60.0 + dt.second() as f64 / 3600.0
}

pub fn parse_date_hm(date: NaiveDate, hm: &str) -> Option<i64> {
    let trimmed = hm.trim();
    let time = parse_hm_flexible(trimmed)
        .or_else(|| NaiveTime::parse_from_str(trimmed, "%H:%M:%S").ok())?;
    let naive = date.and_time(time);
    Local
        .from_local_datetime(&naive)
        .earliest()
        .or_else(|| Local.from_local_datetime(&naive).latest())
        .map(|dt| dt.timestamp())
}

/// Let a time entry accept shorthand (`13`, `1300`, `930`) and rewrite it to `HH:MM`
/// when the user presses Enter or leaves the field. Unparseable text is left untouched
/// so the dialog's own validation can report it.
pub fn autofill_hm(entry: &gtk::Entry) {
    fn normalize(entry: &gtk::Entry) {
        let text = entry.text();
        if let Some(t) = parse_hm_flexible(&text) {
            let formatted = t.format("%H:%M").to_string();
            if formatted != text.as_str() {
                entry.set_text(&formatted);
                entry.set_position(-1);
            }
        }
    }
    entry.connect_activate(normalize);
    let focus = gtk::EventControllerFocus::new();
    let weak = entry.downgrade();
    focus.connect_leave(move |_| {
        if let Some(e) = weak.upgrade() {
            normalize(&e);
        }
    });
    entry.add_controller(focus);
}
