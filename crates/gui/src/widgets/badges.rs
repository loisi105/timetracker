use gtk4 as gtk;
use gtk4::prelude::*;
use timetracker_core::{
    format_signed_hm, location_display_label, AbsencePortion, DayStatus, SegmentKind, TrackerState,
};

pub fn tracker_state_pill(state: TrackerState, break_label: Option<&str>) -> gtk::Label {
    let text = match (state, break_label) {
        (TrackerState::Paused, Some(lbl)) if !lbl.is_empty() => format!("Paused · {lbl}"),
        _ => state.display_label().to_string(),
    };
    let pill = gtk::Label::new(Some(&text));
    pill.add_css_class("tt-pill");
    pill.add_css_class(match state {
        TrackerState::Working => "tt-pill-working",
        TrackerState::Paused => "tt-pill-paused",
        TrackerState::Stopped => "tt-pill-stopped",
        TrackerState::Away => "tt-pill-away",
    });
    pill
}

pub fn day_status_pill(status: DayStatus, portion: AbsencePortion) -> Option<gtk::Label> {
    if status == DayStatus::Normal {
        return None;
    }
    let suffix = match portion {
        AbsencePortion::Half => " (½)",
        AbsencePortion::Remainder => " (Rest)",
        _ => "",
    };
    let pill = gtk::Label::new(Some(&format!("{}{}", status.display_label(), suffix)));
    pill.add_css_class("tt-pill");
    pill.add_css_class(match status {
        DayStatus::Sick => "tt-pill-sick",
        DayStatus::Vacation => "tt-pill-vacation",
        DayStatus::PublicHoliday => "tt-pill-holiday",
        DayStatus::Normal => "tt-pill-stopped",
    });
    Some(pill)
}

/// Home Office / Office render as an icon (full name in the tooltip); custom locations as text.
pub fn location_pill(location: &str) -> gtk::Label {
    let name = location_display_label(location);
    let (text, class) = match location {
        "office" => ("🏢", Some("tt-pill-office")),
        "home_office" => ("🏠", Some("tt-pill-home")),
        _ => (name.as_str(), None),
    };
    let pill = gtk::Label::new(Some(text));
    pill.add_css_class("tt-pill");
    if let Some(class) = class {
        pill.add_css_class(class);
    }
    pill.set_tooltip_text(Some(&name));
    pill
}

pub fn segment_kind_pill(kind: SegmentKind, label: Option<&str>) -> gtk::Label {
    let text = match kind {
        SegmentKind::Work => label.unwrap_or("Work"),
        SegmentKind::Break => label.unwrap_or("Break"),
    };
    let pill = gtk::Label::new(Some(text));
    pill.add_css_class("tt-pill");
    pill.add_css_class(match kind {
        SegmentKind::Work => "tt-pill-working",
        SegmentKind::Break => "tt-pill-paused",
    });
    pill
}

pub fn signed_delta_label(delta_secs: i64) -> gtk::Label {
    let lbl = gtk::Label::new(Some(&format_signed_hm(delta_secs)));
    if delta_secs < 0 {
        lbl.add_css_class("tt-neg");
    } else if delta_secs > 0 {
        lbl.add_css_class("tt-pos");
    } else {
        lbl.add_css_class("tt-mono");
    }
    lbl
}
