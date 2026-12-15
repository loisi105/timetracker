use gtk4 as gtk;
use gtk4::prelude::*;
use libadwaita as adw;

pub fn kpi_card(title: &str, value: &str, subtitle: &str, value_class: Option<&str>) -> gtk::Box {
    let card = gtk::Box::new(gtk::Orientation::Vertical, 3);
    card.add_css_class("tt-kpi-card");
    card.set_hexpand(true);
    card.set_width_request(155);

    let title_lbl = gtk::Label::new(Some(&title.to_uppercase()));
    title_lbl.add_css_class("tt-kpi-label");
    title_lbl.set_xalign(0.0);
    title_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);

    let val_lbl = gtk::Label::new(Some(value));
    val_lbl.add_css_class("tt-kpi-value");
    if let Some(cls) = value_class {
        val_lbl.add_css_class(cls);
    }
    val_lbl.set_xalign(0.0);
    val_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);

    let sub_lbl = gtk::Label::new(Some(subtitle));
    sub_lbl.add_css_class("tt-kpi-sub");
    sub_lbl.set_xalign(0.0);
    sub_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
    sub_lbl.set_tooltip_text(Some(subtitle));

    card.append(&title_lbl);
    card.append(&val_lbl);
    card.append(&sub_lbl);
    card
}

/// Flows KPI cards naturally to fill whatever width the window has without hardcoded breakpoints.
pub fn kpi_flow(cards: Vec<gtk::Box>) -> gtk::FlowBox {
    let flow = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .homogeneous(true)
        .min_children_per_line(1)
        .max_children_per_line(4)
        .column_spacing(10)
        .row_spacing(10)
        .hexpand(true)
        .build();
    flow.add_css_class("tt-kpi-flow");
    for card in cards {
        flow.append(&card);
    }
    flow
}

/// Arranges two panels according to the user's chosen orientation (Horizontal side-by-side or Vertical stacked).
pub fn layout_two_panels(
    first: &impl IsA<gtk::Widget>,
    second: &impl IsA<gtk::Widget>,
    horizontal: bool,
) -> gtk::Box {
    let orient = if horizontal {
        gtk::Orientation::Horizontal
    } else {
        gtk::Orientation::Vertical
    };
    let container = gtk::Box::new(orient, 14);
    container.set_homogeneous(horizontal);
    first.set_hexpand(true);
    second.set_hexpand(true);
    if horizontal {
        first.set_valign(gtk::Align::Start);
        second.set_valign(gtk::Align::Start);
    }
    container.append(first);
    container.append(second);
    container
}

/// Creates a horizontally wrapping container so controls never overflow narrow tiled windows.
pub fn wrap_row(spacing: i32) -> adw::WrapBox {
    adw::WrapBox::builder()
        .child_spacing(spacing)
        .line_spacing(spacing)
        .build()
}

pub fn section_title(text: &str) -> gtk::Label {
    let lbl = gtk::Label::new(Some(text));
    lbl.add_css_class("tt-section-title");
    lbl.set_xalign(0.0);
    lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
    lbl
}

pub fn form_field(caption: &str, widget: &impl IsA<gtk::Widget>) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 4);
    b.set_hexpand(true);
    let l = gtk::Label::new(Some(&caption.to_uppercase()));
    l.add_css_class("tt-kpi-label");
    l.set_xalign(0.0);
    b.append(&l);
    b.append(widget);
    b
}

pub fn icon_action_button(icon_name: &str, tooltip: &str) -> gtk::Button {
    let btn = gtk::Button::from_icon_name(icon_name);
    btn.add_css_class("flat");
    btn.add_css_class("tt-icon-btn");
    btn.set_tooltip_text(Some(tooltip));
    btn
}

pub fn clear_box(container: &gtk::Box) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

/// Make `target` behave like a click on `button` (e.g. clicking a log row opens its editor).
pub fn click_activates(target: &impl IsA<gtk::Widget>, button: &gtk::Button) {
    let gesture = gtk::GestureClick::new();
    gesture.set_button(gtk::gdk::BUTTON_PRIMARY);
    let button = button.downgrade();
    gesture.connect_released(move |g, _, _, _| {
        if let Some(b) = button.upgrade() {
            g.set_state(gtk::EventSequenceState::Claimed);
            b.emit_clicked();
        }
    });
    target.add_controller(gesture);
    target.set_cursor_from_name(Some("pointer"));
}
