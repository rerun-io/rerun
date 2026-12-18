use egui::{Id, Pos2, Rect, Ui};

use crate::egui_ext::garbage_collect::EguiMemoryGarbageCollector;

/// Space in UI points between the pointer and the card, leaving room around the pointer.
const CARD_GAP: f32 = 12.0;

/// Time in seconds the pointer must hover an item before the card appears.
const CARD_DELAY_SECS: f64 = 0.3;

/// Time in seconds the card stays open after the pointer leaves, giving time to reach it.
const CARD_LINGER_SECS: f64 = 0.3;

/// A card for the item that the pointer hovers in an area, shown next to the pointer.
///
/// Unlike a tooltip, the pointer can move onto the card and interact with it.
/// The card appears after a short delay and stays in place when the pointer moves to another
/// item.
/// Panning or zooming the area closes it.
///
/// Call [`Self::begin`] before showing the content of the area, and [`HoverCardFrame::show`]
/// after it.
/// A frame without [`Self::begin`] closes the card.
pub struct HoverCard {
    id: Id,
    rect: Rect,
}

impl HoverCard {
    /// `rect` is the area with the hovered items.
    pub fn new(id: Id, rect: Rect) -> Self {
        Self { id, rect }
    }

    /// Updates the card from the item that the pointer hovers in this frame.
    ///
    /// Reads scrolling, so call it before the content of the area consumes it.
    pub fn begin<K>(self, ui: &Ui, hovered: Option<K>) -> HoverCardFrame<K>
    where
        K: Clone + PartialEq + Send + Sync + 'static,
    {
        let Self { id, rect } = self;
        ui.ctx()
            .plugin_or_default::<EguiMemoryGarbageCollector>()
            .lock()
            .add(id, move |egui_ctx| {
                egui_ctx.data_mut(|data| data.remove::<CardState<K>>(id));
            });
        let card = next_card(ui, id, rect, hovered);
        HoverCardFrame { id, card }
    }
}

/// A [`HoverCard`] after [`HoverCard::begin`].
#[must_use = "Call `show` to show the card"]
pub struct HoverCardFrame<K> {
    id: Id,
    card: Option<CardState<K>>,
}

impl<K> HoverCardFrame<K>
where
    K: Clone + PartialEq + Send + Sync + 'static,
{
    /// Shows the card once the hover delay has passed, with the contents of `add_contents`
    /// for the hovered item.
    ///
    /// The card frame has no inner margin, the contents add their own.
    pub fn show<R>(self, ui: &Ui, add_contents: impl FnOnce(&mut Ui, &K) -> R) -> Option<R> {
        let Self { id, card } = self;
        let Some(mut card) = card else {
            ui.data_mut(|data| data.remove::<CardState<K>>(id));
            return None;
        };

        let now = ui.input(|input| input.time);
        let wait = CARD_DELAY_SECS - (now - card.hover_time);
        let mut output = None;
        card.rect = if wait > 0.0 {
            ui.ctx().request_repaint_after_secs(wait as f32);
            None
        } else {
            // A shared popup ID keeps the card in place when switching items.
            egui::Popup::new(id.with("popup"), ui.ctx().clone(), card.pos, ui.layer_id())
                .frame(egui::Frame::popup(ui.style()).inner_margin(0))
                .gap(CARD_GAP)
                .align(egui::RectAlign::BOTTOM_START)
                .close_behavior(egui::PopupCloseBehavior::IgnoreClicks)
                .show(|ui| output = Some(add_contents(ui, &card.item)))
                .map(|response| response.response.rect)
        };
        ui.data_mut(|data| data.insert_temp(id, card));
        output
    }
}

/// The card of a hovered item.
#[derive(Clone, Debug)]
struct CardState<K> {
    item: K,

    /// Where the card is shown, the position of the pointer when it started to hover the item.
    pos: Pos2,

    /// The rect of the card in the last frame, if it was shown.
    rect: Option<Rect>,

    /// When the pointer started to hover the item.
    hover_time: f64,

    /// The last time the pointer was on the item or the card, or moved towards the card.
    kept_time: f64,
}

/// Returns the card to show or wait for in this frame, if any.
fn next_card<K>(ui: &Ui, id: Id, rect: Rect, hovered: Option<K>) -> Option<CardState<K>>
where
    K: Clone + PartialEq + Send + Sync + 'static,
{
    // Panning or zooming closes the previous card.
    let previous = ui
        .data_mut(|data| data.get_temp::<CardState<K>>(id))
        .filter(|_| !moves_area(ui, rect));

    let (pointer, pressed, now) = ui.input(|input| {
        (
            input.pointer.latest_pos(),
            input.pointer.any_pressed() || input.pointer.any_down(),
            input.time,
        )
    });
    // A card needs a pointer, and the hovered item must be inside the area.
    let pos = pointer?;
    let hovered = hovered.filter(|_| ui.rect_contains_pointer(rect));
    // A new card starts the hover delay again, or closes if no item is hovered.
    let new_card = |hovered: Option<K>| {
        hovered.map(|item| CardState {
            item,
            pos,
            rect: None,
            hover_time: now,
            kept_time: now,
        })
    };

    let Some(mut card) = previous else {
        return new_card(hovered);
    };

    let on_card = card.rect.is_some_and(|rect| rect.contains(pos));
    let on_item = hovered.as_ref() == Some(&card.item);

    // A button press outside the item and card disables the movement and linger rules.
    let shown_rect = card.rect.filter(|_| !pressed);
    let towards = shown_rect
        .is_some_and(|rect| ui.input(|input| input.pointer.is_moving_towards_rect(&rect)));
    // The card stays while the pointer is on it, on its item, or moves towards it.
    if on_card || on_item || towards {
        card.kept_time = now;
        return Some(card);
    }

    // Keep the card briefly when no other item is hovered.
    let linger = CARD_LINGER_SECS - (now - card.kept_time);
    if shown_rect.is_some() && linger > 0.0 && hovered.is_none() {
        ui.ctx().request_repaint_after_secs(linger as f32);
        return Some(card);
    }

    // Switch to the hovered item or close the card.
    new_card(hovered)
}

/// Whether the pointer pans or zooms the area in `rect` in this frame.
fn moves_area(ui: &Ui, rect: Rect) -> bool {
    let (scrolls, drag_origin) = ui.input(|input| {
        (
            input.smooth_scroll_delta != egui::Vec2::ZERO
                || input.is_scrolling()
                || input.zoom_delta() != 1.0,
            input
                .pointer
                .is_decidedly_dragging()
                .then(|| input.pointer.press_origin())
                .flatten(),
        )
    });
    let drags_area = drag_origin.is_some_and(|origin| {
        rect.contains(origin) && ui.ctx().layer_id_at(origin) == Some(ui.layer_id())
    });
    (scrolls && ui.rect_contains_pointer(rect)) || drags_area
}
