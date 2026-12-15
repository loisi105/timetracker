use gtk4 as gtk;
use gtk4::prelude::*;
use timetracker_core::normalize_location;

const HOME_OFFICE: &str = "home_office";
const OFFICE: &str = "office";

/// Dropdown for a work location: Home Office / Office, plus "Other…" which reveals a
/// free-text entry for custom locations. With `none_label`, an extra first option
/// stands for "no location" (empty string).
#[derive(Clone)]
pub struct LocationPicker {
    root: gtk::Box,
    dropdown: gtk::DropDown,
    custom: gtk::Entry,
    has_none: bool,
}

impl LocationPicker {
    pub fn new(current: &str, none_label: Option<&str>) -> Self {
        let has_none = none_label.is_some();
        let mut labels: Vec<&str> = none_label.into_iter().collect();
        labels.extend(["Home Office", "Office", "Other…"]);
        let dropdown = gtk::DropDown::from_strings(&labels);

        let custom = gtk::Entry::builder()
            .placeholder_text("Custom location")
            .width_chars(10)
            .hexpand(true)
            .build();

        let root = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        root.append(&dropdown);
        root.append(&custom);

        let picker = Self {
            root,
            dropdown,
            custom,
            has_none,
        };

        let current = normalize_location(current);
        let offset = picker.offset();
        let selected = match current.as_str() {
            "" if has_none => 0,
            "" | HOME_OFFICE => offset,
            OFFICE => offset + 1,
            other => {
                picker.custom.set_text(other);
                offset + 2
            }
        };
        picker.dropdown.set_selected(selected);
        picker.custom.set_visible(selected == offset + 2);

        let custom_c = picker.custom.clone();
        picker.dropdown.connect_selected_notify(move |dd| {
            let is_other = dd.selected() == offset + 2;
            custom_c.set_visible(is_other);
            if is_other {
                custom_c.grab_focus();
            }
        });

        picker
    }

    fn offset(&self) -> u32 {
        u32::from(self.has_none)
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    /// The stored location key: "", "home_office", "office" or the normalized custom text.
    pub fn value(&self) -> String {
        match self.dropdown.selected().checked_sub(self.offset()) {
            None => String::new(),
            Some(0) => HOME_OFFICE.to_string(),
            Some(1) => OFFICE.to_string(),
            Some(_) => normalize_location(self.custom.text().as_str()),
        }
    }
}
