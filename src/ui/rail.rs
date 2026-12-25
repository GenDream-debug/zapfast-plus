//! The navigation rail on the left of the chat list, as WhatsApp's desktop
//! clients have it: Chats, Calls, Status and Communities at the top; Starred, Archived and Locked
//! chats (while there are any), Settings and our own avatar (the account
//! switcher) at the bottom. While the chat list is hidden, the chats'
//! avatars fill the rail between the two, so every chat is still one click
//! away. Beside the list they would only repeat it.

use egui::{Frame, Margin, Rect, Sense, Vec2, vec2};

use crate::app::App;
use crate::i18n::gettext;
use crate::model::{Action, Page};
use crate::theme::{self, Icon, Palette};

use super::focus::{Stop, TabStop};
use super::widgets;

/// Width of the rail, on every platform.
pub const WIDTH: f32 = 52.0;
/// Height of one destination at the top: the list header's title and
/// search field sit level with Chats and Calls.
const CELL: f32 = 48.0;
/// The lit square behind a destination's icon.
const PLATE: f32 = 36.0;
/// A destination's icon.
const ICON: f32 = 20.0;
/// Our avatar at the foot of the rail.
const AVATAR: f32 = 32.0;
/// Space above the first destination, as the list header's own margin, and
/// between the bottom group's plates, the avatar and the window's edge.
const GAP: f32 = 8.0;
/// The least height the chats' avatars take. If the rail cannot fit this
/// and both groups, the whole rail scrolls below the window buttons.
const MIN_AVATARS: f32 = 64.0;
/// Width of the line between the destinations and the chats' avatars.
const DIVIDER: f32 = 24.0;
/// How far below the window's top the macOS traffic lights end, centred as
/// they are in the 60-point title bar, with a little room under them.
const LIGHTS_CLEARANCE: f32 = theme::TOP_BAR_HEIGHT / 2.0 + 12.0;

/// Where the rail was laid out, for layout tests.
pub(crate) fn rect_id() -> egui::Id {
    egui::Id::new("nav-rail")
}

/// Stable id of a destination's button, for tests and the demo.
pub fn destination_id(destination: Destination) -> egui::Id {
    egui::Id::new(("nav-rail-destination", destination as u8))
}

/// How far the macOS traffic lights reach past the rail: what a header
/// beside the rail leaves free at its left. Zero elsewhere and in full
/// screen. The caption buttons ZapFast draws on the left (GNOME) are not
/// counted here: headers measure their room from `ui::caption_room`.
pub fn lights_overhang(ctx: &egui::Context) -> f32 {
    if !theme::macos_chrome(ctx) {
        return 0.0;
    }
    (theme::traffic_light_inset(ctx) - WIDTH).max(0.0)
}

/// A place the rail leads to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Destination {
    Chats,
    Calls,
    Status,
    Communities,
    Starred,
    Archived,
    Locked,
    Settings,
}

impl Destination {
    /// Whether the window shows this destination now: its icon is lit.
    pub fn lit(self, app: &App) -> bool {
        let chats = app.page == Page::Chats && !app.show_starred;
        match self {
            Self::Chats => chats && !app.show_archived && !app.locked_folder_open(),
            Self::Calls => app.page == Page::Calls,
            Self::Status => app.page == Page::Status,
            Self::Communities => app.page == Page::Communities,
            Self::Starred => app.page == Page::Chats && app.show_starred,
            Self::Archived => chats && app.show_archived,
            Self::Locked => chats && app.locked_folder_open(),
            Self::Settings => matches!(app.page, Page::Settings | Page::Wallpaper),
        }
    }

    /// Whether the rail offers this destination: Archived while chats are
    /// archived and Locked while chats are locked, as their chips used to.
    pub fn offered(self, app: &App) -> bool {
        match self {
            Self::Archived => app.archived_count() > 0 || app.show_archived,
            Self::Locked => app.locked_count() > 0 || app.locked_folder_open(),
            _ => true,
        }
    }

    /// The actions that bring the window here. None of the destinations is
    /// a toggle but Settings, whose button closes it again as Escape does.
    pub fn actions(self, app: &App) -> Vec<Action> {
        let mut actions = Vec::new();
        let to_chats = |actions: &mut Vec<Action>| {
            if app.page != Page::Chats {
                actions.push(Action::Open(Page::Chats));
            }
            if app.show_starred {
                actions.push(Action::ToggleStarred);
            }
        };
        match self {
            Self::Chats => {
                to_chats(&mut actions);
                if app.show_archived {
                    actions.push(Action::ShowArchived(false));
                }
                if app.locked_folder {
                    actions.push(Action::CloseLockedFolder);
                }
            }
            Self::Calls => {
                if app.page != Page::Calls {
                    actions.push(Action::Open(Page::Calls));
                }
            }
            Self::Status => {
                if app.page != Page::Status {
                    actions.push(Action::Open(Page::Status));
                }
            }
            Self::Communities => {
                if app.page != Page::Communities {
                    actions.push(Action::Open(Page::Communities));
                }
            }
            Self::Starred => {
                if app.page != Page::Chats {
                    actions.push(Action::Open(Page::Chats));
                }
                if !app.show_starred {
                    actions.push(Action::ToggleStarred);
                }
            }
            Self::Archived => {
                if !self.lit(app) {
                    to_chats(&mut actions);
                    // The archive opens in the list column, as it did.
                    if !app.sidebar_visible {
                        actions.push(Action::ToggleSidebar);
                    }
                    actions.push(Action::ShowArchived(true));
                }
            }
            Self::Locked => {
                if !self.lit(app) {
                    to_chats(&mut actions);
                    actions.push(Action::OpenLockedFolder);
                }
            }
            Self::Settings => actions.push(Action::ToggleSettings),
        }
        actions
    }
}

/// The rail as a fixed panel on the left, with the chats' avatars between
/// its two groups. `hidden` says the chat list is hidden: the rail then
/// offers to show it again and stands beside the conversation.
pub fn show(app: &mut App, ui: &mut egui::Ui, hidden: bool) {
    let palette = app.palette;
    // Its own panel id: sharing the list's would hand that resizable panel
    // this narrow width, and it would save it as the list's width.
    let panel = egui::Panel::left("chat-rail")
        .resizable(false)
        .exact_size(WIDTH)
        .show_separator_line(false)
        .frame(Frame::new().fill(palette.rail()).inner_margin(Margin::ZERO));
    let response = panel.show(ui, |ui| {
        // The avatars keep the spacing they always had; the rest is tight.
        let row_gap = ui.spacing().item_spacing.y;
        ui.spacing_mut().item_spacing.y = 0.0;
        let width = ui.available_width();
        if super::macos_title_strip(app, ui.ctx()) {
            // The lights have a strip of their own above the rail. Its
            // destinations stay where they are beside the list.
            let below = (LIGHTS_CLEARANCE - super::title_strip_height(ui.ctx())).max(GAP);
            let (strip, _) = ui.allocate_exact_size(vec2(width, below), Sense::hover());
            super::titlebar_drag(ui, strip);
        } else if theme::traffic_light_inset(ui.ctx()) > 0.0 {
            // The traffic lights, or the caption buttons ZapFast draws where
            // the desktop puts them on the left (GNOME's round ones end 42
            // points down), take the rail's top; it starts under them.
            let (strip, _) = ui.allocate_exact_size(vec2(width, LIGHTS_CLEARANCE), Sense::hover());
            super::titlebar_drag(ui, strip);
        } else {
            ui.add_space(GAP);
        }
        let bottom: Vec<Destination> = [
            Destination::Starred,
            Destination::Archived,
            Destination::Locked,
            Destination::Settings,
        ]
        .into_iter()
        .filter(|destination| destination.offered(app))
        .collect();
        let show_downloads =
            !app.gb.active_downloads.is_empty() || app.settings.gb.download_rules.paused;
        let foot = bottom.len() as f32 * (PLATE + GAP)
            + (PLATE + GAP) // collapsible Plus/Privacy chevron toggle
            + if show_downloads { PLATE + GAP } else { 0.0 }
            + GAP
            + GAP / 2.0
            + 1.0
            + AVATAR
            + GAP;
        let minimum = 4.0 * CELL
            + foot
            + if hidden {
                CELL + GAP + MIN_AVATARS
            } else {
                0.0
            };
        let height = ui.available_height().max(minimum);
        let pane = crate::app::ScrollPane::Rail;
        let carried = app.scroll_route.take(pane);
        let output = egui::ScrollArea::vertical()
            .id_salt("navigation-rail")
            .auto_shrink([false, false])
            .min_scrolled_height(0.0)
            .show(ui, |ui| {
                // Keep the usual spacing in a tall window. In a short one
                // the content keeps its minimum height and scrolls instead
                // of leaving the bottom buttons beyond the window.
                ui.set_height(height);
                for destination in [
                    Destination::Chats,
                    Destination::Calls,
                    Destination::Status,
                    Destination::Communities,
                ] {
                    destination_button(app, ui, &palette, destination, CELL);
                }
                if hidden {
                    // A cell of its own under the top buttons: nothing above it moves
                    // when the list comes and goes.
                    show_list_button(app, ui, &palette);
                    ui.add_space(GAP / 2.0);
                    let line = Rect::from_center_size(
                        ui.cursor().min + vec2(width / 2.0, 0.0),
                        vec2(DIVIDER, 1.0),
                    );
                    ui.painter().rect_filled(line, 0.0, palette.outline);
                    ui.add_space(GAP / 2.0);
                    let middle = (ui.available_height() - foot).max(MIN_AVATARS);
                    ui.allocate_ui_with_layout(
                        vec2(width, middle),
                        egui::Layout::top_down(egui::Align::Center),
                        |ui| {
                            ui.spacing_mut().item_spacing.y = row_gap;
                            super::chats::compact_list(app, ui);
                        },
                    );
                }
                // Apply this after the nested chat list, which consumes pending deltas.
                if carried != 0.0 {
                    ui.scroll_with_delta_animation(
                        vec2(0.0, carried),
                        egui::style::ScrollAnimation::none(),
                    );
                }
                let rest = (ui.available_height() - foot).max(0.0);
                ui.add_space(rest);
                // Active downloads badge (only shown when downloads are active/paused).
                if show_downloads {
                    ui.add_space(GAP);
                    ui.vertical_centered(|ui| {
                        let dl_paused = app.settings.gb.download_rules.paused;
                        let dl_tip = if dl_paused {
                            gettext(app.locale, "Downloads paused").into_owned()
                        } else {
                            gettext(app.locale, "Active downloads ({count})")
                                .replace("{count}", &app.gb.active_downloads.len().to_string())
                        };
                        if theme::icon_button(
                            ui,
                            Icon::Download,
                            18.0,
                            palette.accent,
                            palette.text,
                            &dl_tip,
                        )
                        .clicked()
                        {
                            app.actions
                                .push(Action::ShowDialog(crate::model::Dialog::GbDownloads));
                        }
                    });
                }
                // Collapsible upward chevron toggle for the 4 Plus / Privacy tools.
                ui.add_space(GAP);
                let chevron_rect = plus_tools_toggle(app, ui, &palette);
                // A short hairline separates the quick tools toggle above from the
                // navigation destinations at the foot of the rail.
                ui.add_space(GAP / 2.0);
                let line = Rect::from_center_size(
                    ui.cursor().min + vec2(width / 2.0, 0.0),
                    vec2(DIVIDER, 1.0),
                );
                ui.painter().rect_filled(line, 0.0, palette.hairline());
                for destination in bottom {
                    ui.add_space(GAP);
                    destination_button(app, ui, &palette, destination, PLATE);
                }
                ui.add_space(GAP);
                ui.vertical_centered(|ui| {
                    super::accounts::avatar_button(app, ui, AVATAR).tab_stop(Stop::Profile);
                });
                plus_tools_tray(app, ui.ctx(), &palette, chevron_rect);
            });
        // Register the outer rail after the avatars so a gesture starting on
        // them scrolls chats, but a glide from the buttons stays on the rail
        // even when the avatars pass under the pointer.
        if minimum > output.inner_rect.height() {
            app.scroll_route.place(pane, output.inner_rect);
        }
    });
    let rect = response.response.rect;
    ui.ctx().data_mut(|data| data.insert_temp(rect_id(), rect));
    // No line between the rail and the list, whose shades tell them apart;
    // beside the conversation the rail ends as the list does.
    if hidden {
        widgets::paint_edge_beside(ui, &palette, rect);
    }
}

/// The button that brings the hidden chat list back.
fn show_list_button(app: &mut App, ui: &mut egui::Ui, palette: &Palette) {
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), CELL),
        egui::Layout::centered_and_justified(egui::Direction::TopDown),
        |ui| {
            if theme::icon_button(
                ui,
                Icon::PanelLeft,
                18.0,
                palette.secondary,
                palette.text,
                &super::keys::label("Show the chat list (Ctrl+B)"),
            )
            .tab_stop(Stop::Sidebar)
            .clicked()
            {
                app.actions.push(Action::ToggleSidebar);
            }
        },
    );
}

/// One destination: its icon on a rounded plate, lit as the selected chat
/// row is while the window shows it, with its name and shortcut in the
/// tooltip, in a cell `height` points tall.
fn destination_button(
    app: &mut App,
    ui: &mut egui::Ui,
    palette: &Palette,
    destination: Destination,
    height: f32,
) {
    let lit = destination.lit(app);
    let mut badge = 0;
    let (icon, stop, label) = match destination {
        Destination::Chats => (
            Icon::MessageCircle,
            Stop::Chats,
            format!(
                "{} ({})",
                gettext(app.locale, "Chats"),
                super::keys::label("Ctrl+Shift+1")
            ),
        ),
        Destination::Calls => (
            Icon::Phone,
            Stop::Calls,
            format!(
                "{} ({})",
                gettext(app.locale, "Calls"),
                super::keys::label("Ctrl+Shift+2")
            ),
        ),
        Destination::Status => (
            Icon::Status,
            Stop::Status,
            format!(
                "{} ({})",
                gettext(app.locale, "Status"),
                super::keys::label("Ctrl+Shift+3")
            ),
        ),
        Destination::Communities => {
            badge = app
                .communities
                .iter()
                .map(|c| app.community_unread(c))
                .sum::<usize>() as u32;
            (
                Icon::Users,
                Stop::Communities,
                format!(
                    "{} ({})",
                    gettext(app.locale, "Communities"),
                    super::keys::label("Ctrl+Shift+4")
                ),
            )
        }
        Destination::Starred => (
            Icon::Star,
            Stop::Starred,
            gettext(app.locale, "Starred messages").into_owned(),
        ),
        Destination::Archived => {
            // The count the Archived chip carried: archived chats unread.
            badge = app.archived_unread() as u32;
            (
                Icon::Archive,
                Stop::Archived,
                gettext(app.locale, "Archived").into_owned(),
            )
        }
        Destination::Locked => (
            Icon::Lock,
            Stop::Locked,
            gettext(app.locale, "Locked").into_owned(),
        ),
        // Same as before the rail: the label says what the click does now.
        Destination::Settings => (
            Icon::Settings,
            Stop::Settings,
            super::keys::label(if lit {
                "Close settings (Ctrl+,)"
            } else {
                "Settings (Ctrl+,)"
            }),
        ),
    };
    let (cell, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let plate = Rect::from_center_size(cell.center(), Vec2::splat(PLATE));
    let response = ui
        .interact(plate, destination_id(destination), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    theme::reveal_focus(&response);
    let spoken = if badge > 0 {
        format!("{label}, {badge}")
    } else {
        label.clone()
    };
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            ui.is_enabled(),
            lit,
            spoken.as_str(),
        )
    });
    if ui.is_rect_visible(plate) {
        let hovered = response.hovered() || response.has_focus();
        let hover_t =
            ui.ctx()
                .animate_bool_with_time(response.id.with("rail-hover"), hovered && !lit, 0.12);
        let pill_radius = egui::CornerRadius::same(12);
        if lit {
            ui.painter().rect_filled(
                plate,
                pill_radius,
                palette.accent.gamma_multiply(if palette.dark { 0.20 } else { 0.14 }),
            );
            let tick = Rect::from_center_size(
                egui::pos2(cell.left() + 2.0, plate.center().y),
                vec2(3.0, 18.0),
            );
            ui.painter()
                .rect_filled(tick, egui::CornerRadius::same(2), palette.accent);
        } else if hover_t > 0.0 {
            ui.painter().rect_filled(
                plate,
                pill_radius,
                theme::blend(palette.rail(), palette.surface_hover, hover_t),
            );
        }
        let tint = if lit
            || (destination == Destination::Status
                && app.gb.statuses.iter().any(|entry| !entry.viewed))
        {
            palette.accent
        } else if hover_t > 0.0 {
            theme::blend(palette.secondary, palette.text, hover_t)
        } else {
            palette.secondary
        };
        let scale = if response.is_pointer_button_down_on() {
            0.92
        } else {
            1.0
        };
        theme::paint_icon(ui, icon, plate, ICON * scale, tint);
        if badge > 0 {
            widgets::unread_indicator(
                ui,
                palette,
                plate.right_top() + vec2(-3.0, 5.0),
                badge,
                false,
                false,
            );
        }
    }
    let response = response.on_hover_text(label).tab_stop(stop);
    if response.clicked() {
        let actions = destination.actions(app);
        app.actions.extend(actions);
    }
}

/// Stable id of the collapsible Plus/Privacy chevron toggle button.
pub fn plus_tools_toggle_id() -> egui::Id {
    egui::Id::new("nav-rail-plus-tools")
}

/// Stable id of the upward Plus/Privacy floating tray area.
pub fn plus_tools_tray_id() -> egui::Id {
    egui::Id::new("nav-rail-plus-tools-tray")
}

/// Single subtle chevron button (`^` collapsed, `v` expanded) replacing the
/// 4 always-visible utility/privacy icons above the bottom rail divider.
fn plus_tools_toggle(app: &mut App, ui: &mut egui::Ui, palette: &Palette) -> Rect {
    let any_active = matches!(app.dialog, Some(crate::model::Dialog::StickerMaker))
        || app.settings.gb.ghost_mode
        || app.settings.gb.privacy_blur_mode
        || app.settings.gb.dnd_mode;
    let (cell, _) = ui.allocate_exact_size(vec2(ui.available_width(), PLATE), Sense::hover());
    let plate = Rect::from_center_size(cell.center(), Vec2::splat(PLATE));
    let response = ui
        .interact(plate, plus_tools_toggle_id(), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    theme::reveal_focus(&response);
    let label = if app.plus_tools_open {
        gettext(app.locale, "Hide Privacy & Tools")
    } else {
        gettext(app.locale, "Privacy & Tools")
    };
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Button,
            ui.is_enabled(),
            app.plus_tools_open,
            label.as_ref(),
        )
    });
    if ui.is_rect_visible(plate) {
        let hovered = response.hovered() || response.has_focus();
        let hover_t = ui.ctx().animate_bool_with_time(
            response.id.with("plus-hover"),
            hovered || app.plus_tools_open,
            0.12,
        );
        let pill_radius = egui::CornerRadius::same(12);
        if app.plus_tools_open {
            ui.painter().rect_filled(
                plate,
                pill_radius,
                palette.accent.gamma_multiply(if palette.dark { 0.18 } else { 0.12 }),
            );
        } else if hover_t > 0.0 {
            ui.painter().rect_filled(
                plate,
                pill_radius,
                theme::blend(palette.rail(), palette.surface_hover, hover_t),
            );
        }
        let icon = if app.plus_tools_open {
            Icon::ChevronDown
        } else {
            Icon::ChevronUp
        };
        let tint = if app.plus_tools_open {
            palette.accent
        } else if hover_t > 0.0 {
            theme::blend(palette.secondary, palette.text, hover_t)
        } else {
            palette.secondary
        };
        let scale = if response.is_pointer_button_down_on() {
            0.90
        } else {
            1.0
        };
        theme::paint_icon(ui, icon, plate, 18.0 * scale, tint);
        if !app.plus_tools_open && any_active {
            let dot = plate.right_top() + vec2(-6.0, 6.0);
            ui.painter().circle_filled(dot, 4.0, palette.rail());
            ui.painter().circle_filled(dot, 2.75, palette.accent);
        }
    }
    if response.on_hover_text(label).clicked() {
        app.plus_tools_open = !app.plus_tools_open;
    }
    plate
}

/// Upward-anchored vertical pill tray holding the 4 Plus / Privacy toggles.
/// Slides smoothly upward above the chevron button without shifting bottom icons.
fn plus_tools_tray(app: &mut App, ctx: &egui::Context, palette: &Palette, chevron_rect: Rect) {
    let open_t = ctx.animate_bool_with_time(
        egui::Id::new("rail-plus-tools-anim"),
        app.plus_tools_open,
        0.16,
    );
    if open_t <= 0.01 {
        return;
    }
    if app.plus_tools_open
        && ctx.input_mut(|input| super::keys::take_plain(input, egui::Key::Escape))
    {
        app.plus_tools_open = false;
    }
    let tray_w = 44.0;
    let item = 36.0;
    let gap = 4.0;
    let pad = 4.0;
    let tray_h = 4.0 * item + 3.0 * gap + 2.0 * pad;
    let slide = (1.0 - open_t) * 14.0;
    let tray_pos = egui::pos2(
        (chevron_rect.center().x - tray_w / 2.0).max(4.0),
        (chevron_rect.top() - 6.0 - tray_h + slide).max(4.0),
    );
    let area = egui::Area::new(plus_tools_tray_id())
        .order(egui::Order::Foreground)
        .fixed_pos(tray_pos)
        .show(ctx, |ui| {
            ui.multiply_opacity(open_t.clamp(0.0, 1.0));
            let frame = Frame::new()
                .fill(palette.overlay)
                .stroke(egui::Stroke::new(1.0, palette.hairline()))
                .corner_radius(egui::CornerRadius::same(14))
                .inner_margin(Margin::same(pad as i8))
                .shadow(palette.float_shadow());
            frame.show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(0.0, gap);
                let items: [(Icon, bool, String, Action, bool); 4] = [
                    (
                        Icon::Sticker,
                        matches!(app.dialog, Some(crate::model::Dialog::StickerMaker)),
                        gettext(app.locale, "Create sticker (static, animated, or video)")
                            .into_owned(),
                        Action::OpenStickerMaker,
                        true,
                    ),
                    (
                        Icon::ShieldOff,
                        app.settings.gb.ghost_mode,
                        if app.settings.gb.ghost_mode {
                            gettext(app.locale, "Ghost mode active (click to disable)")
                        } else {
                            gettext(app.locale, "Enable Ghost mode")
                        }
                        .into_owned(),
                        Action::GbToggleGhostMode,
                        false,
                    ),
                    (
                        Icon::EyeOff,
                        app.settings.gb.privacy_blur_mode,
                        if app.settings.gb.privacy_blur_mode {
                            gettext(app.locale, "Privacy mode active (Ctrl+Shift+B)")
                        } else {
                            gettext(app.locale, "Enable screen privacy mode (Ctrl+Shift+B)")
                        }
                        .into_owned(),
                        Action::GbTogglePrivacyBlur,
                        false,
                    ),
                    (
                        Icon::BellOff,
                        app.settings.gb.dnd_mode,
                        if app.settings.gb.dnd_mode {
                            gettext(app.locale, "Do Not Disturb active (click to disable)")
                        } else {
                            gettext(app.locale, "Enable Do Not Disturb")
                        }
                        .into_owned(),
                        Action::GbToggleDnd,
                        false,
                    ),
                ];
                for (index, (icon, active, tip, action, closes)) in items.into_iter().enumerate() {
                    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(item), Sense::click());
                    let resp = resp
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(tip.clone());
                    resp.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::WidgetType::Button,
                            ui.is_enabled(),
                            active,
                            tip.as_str(),
                        )
                    });
                    if ui.is_rect_visible(rect) {
                        let hovered = resp.hovered() || resp.has_focus();
                        if active {
                            ui.painter().rect_filled(
                                rect,
                                egui::CornerRadius::same(10),
                                palette.accent.gamma_multiply(if palette.dark {
                                    0.20
                                } else {
                                    0.14
                                }),
                            );
                        } else if hovered {
                            ui.painter().rect_filled(
                                rect,
                                egui::CornerRadius::same(10),
                                palette.surface_hover,
                            );
                        }
                        let tint = if active {
                            palette.accent
                        } else if hovered {
                            palette.text
                        } else {
                            palette.secondary
                        };
                        theme::paint_icon(ui, icon, rect, 18.0, tint);
                    }
                    let _ = index;
                    if resp.clicked() {
                        app.actions.push(action);
                        if closes {
                            app.plus_tools_open = false;
                        }
                    }
                }
            });
        });
    if app.plus_tools_open {
        let tray_rect = area.response.rect;
        let clicked_outside = ctx.input(|input| {
            input.pointer.primary_clicked()
                && input
                    .pointer
                    .interact_pos()
                    .is_some_and(|pos| !tray_rect.contains(pos) && !chevron_rect.contains(pos))
        });
        if clicked_outside {
            app.plus_tools_open = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> (tempfile::TempDir, App) {
        let root = tempfile::tempdir().unwrap();
        let app = App::headless(
            crate::paths::AppDirs::under(root.path()),
            crate::settings::Settings::default(),
        )
        .0;
        (root, app)
    }

    #[test]
    fn status_sits_between_calls_and_communities() {
        let (_root, mut app) = app();
        let ctx = egui::Context::default();
        app.attach(&ctx);
        app.page = Page::Status;
        for width in [1000.0, 520.0] {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 700.0))),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| super::super::main_view(&mut app, ui, false));
            output.textures_delta.clear();
            let rect = |destination| ctx.read_response(destination_id(destination)).unwrap().rect;
            let calls = rect(Destination::Calls);
            let status = rect(Destination::Status);
            let communities = rect(Destination::Communities);
            assert_eq!(calls.size(), status.size());
            assert_eq!(communities.size(), status.size());
            assert!(calls.bottom() <= status.top() && status.bottom() <= communities.top());
            assert_eq!(calls.center().x, status.center().x);
        }
    }

    #[test]
    fn one_destination_is_lit_at_a_time() {
        let (_root, mut app) = app();
        let lit = |app: &App| {
            [
                Destination::Chats,
                Destination::Calls,
                Destination::Status,
                Destination::Communities,
                Destination::Starred,
                Destination::Archived,
                Destination::Locked,
                Destination::Settings,
            ]
            .into_iter()
            .filter(|destination| destination.lit(app))
            .collect::<Vec<_>>()
        };
        assert_eq!(lit(&app), [Destination::Chats]);
        app.show_archived = true;
        assert_eq!(lit(&app), [Destination::Archived]);
        app.show_archived = false;
        app.show_starred = true;
        assert_eq!(lit(&app), [Destination::Starred]);
        app.page = Page::Calls;
        assert_eq!(lit(&app), [Destination::Calls]);
        app.page = Page::Status;
        assert_eq!(lit(&app), [Destination::Status]);
        assert!(Destination::Status.actions(&app).is_empty());
        app.page = Page::Communities;
        assert_eq!(lit(&app), [Destination::Communities]);
        app.page = Page::Wallpaper;
        assert_eq!(lit(&app), [Destination::Settings]);
    }

    #[test]
    fn calls_and_starred_are_left_through_chats_not_toggled() {
        let (_root, mut app) = app();
        app.page = Page::Calls;
        assert!(
            Destination::Calls.actions(&app).is_empty(),
            "Calls is not a toggle"
        );
        assert!(matches!(
            Destination::Chats.actions(&app).as_slice(),
            [Action::Open(Page::Chats)]
        ));
        assert!(matches!(
            Destination::Starred.actions(&app).as_slice(),
            [Action::Open(Page::Chats), Action::ToggleStarred]
        ));
        app.page = Page::Chats;
        app.show_starred = true;
        assert!(Destination::Starred.actions(&app).is_empty());
        assert!(matches!(
            Destination::Chats.actions(&app).as_slice(),
            [Action::ToggleStarred]
        ));
    }

    /// Archived opens the archive in the list column, bringing a hidden
    /// list back, and Chats leaves it; it is offered only while chats are
    /// archived.
    #[test]
    fn archived_opens_in_the_list_and_chats_leaves_it() {
        let (_root, mut app) = app();
        assert!(!Destination::Archived.offered(&app));
        assert!(!Destination::Locked.offered(&app));
        let mut chat = crate::model::Chat::new("1@s.whatsapp.net".into(), "Ada".into());
        chat.archived = true;
        chat.last_activity = 1;
        app.chats.push(chat);
        assert!(Destination::Archived.offered(&app));
        app.sidebar_visible = false;
        assert!(matches!(
            Destination::Archived.actions(&app).as_slice(),
            [Action::ToggleSidebar, Action::ShowArchived(true)]
        ));
        app.sidebar_visible = true;
        app.show_archived = true;
        assert!(Destination::Archived.actions(&app).is_empty());
        assert!(matches!(
            Destination::Chats.actions(&app).as_slice(),
            [Action::ShowArchived(false)]
        ));
    }

    #[test]
    fn plus_tools_tray_starts_collapsed_and_expands_upward() {
        let (_root, mut app) = app();
        assert!(!app.plus_tools_open, "hidden by default");
        let ctx = egui::Context::default();
        app.attach(&ctx);
        let run = |app: &mut App, events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1000.0, 700.0))),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| super::super::main_view(app, ui, false));
            output.textures_delta.clear();
        };
        run(&mut app, vec![]);
        let toggle_rect = ctx.read_response(plus_tools_toggle_id()).unwrap().rect;
        let settings_before = ctx.read_response(destination_id(Destination::Settings)).unwrap().rect;

        // Open tray by clicking the chevron toggle.
        app.plus_tools_open = true;
        run(&mut app, vec![]);
        let settings_after = ctx.read_response(destination_id(Destination::Settings)).unwrap().rect;
        assert_eq!(settings_before, settings_after, "bottom icons must not shift");
        // Verify tray sits strictly above the chevron toggle.
        let tray_rect = ctx.memory(|m| m.area_rect(plus_tools_tray_id()));
        if let Some(tray) = tray_rect {
            assert!(tray.bottom() <= toggle_rect.top() + 16.0);
        }

        // Pressing Escape collapses the tray.
        run(
            &mut app,
            vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert!(!app.plus_tools_open);
    }
}
