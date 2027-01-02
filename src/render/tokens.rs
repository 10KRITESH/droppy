// Row heights & vertical spacing (logical px)
pub const TRANSCRIPT_ROW_H: f32 = 21.;
pub const CODE_ROW_H: f32 = 19.;
pub const APPROVAL_ROW_H: f32 = 18.;
pub const DRAFT_ROW_H: f32 = crate::ui::ROW;
pub const MENU_ROW_H: f32 = 36.;

// Layout & timing
#[allow(dead_code)]
pub const RESIZE_MS: f32 = 375.;
pub const STREAM_THROTTLE: std::time::Duration = std::time::Duration::from_millis(50);
pub const CODE_PAD: f32 = 3.;
pub const COPY_ICON_SIZE: f32 = MIN_TARGET;
pub const APPROVAL_BAR_MIN_W_ALWAYS: f32 = 300.;

// Font sizes (logical px; prefer the explicit `Weight` API in `label_weight`/`fitted_weight`)
pub const FONT_COMPOSER: f32 = 16.;
pub const FONT_BODY: f32 = 15.;
pub const FONT_CODE: f32 = 13.5;
pub const FONT_SMALL: f32 = 12.5;
pub const FONT_META: f32 = 12.;
pub const FONT_PILL: f32 = 12.;
pub const FONT_BADGE: f32 = 11.5;

// Corner radii (logical px)
pub const RADIUS_SM: f32 = 4.;
pub const RADIUS_MD: f32 = 8.;
pub const RADIUS_LG: f32 = 10.;
pub const RADIUS_BAR: f32 = 12.;
pub const RADIUS_PILL: f32 = 13.;

// Shared overlay alphas
pub const ALPHA_HAIRLINE: f32 = 0.065;
pub const ALPHA_HOVER: f32 = 0.075;
pub const ALPHA_WASH: f32 = 0.10;
pub const ALPHA_SELECTED_FILL: f32 = 0.16;
pub const ALPHA_PRESSED: f32 = 0.18;
pub const ALPHA_DIM: f32 = 0.72;

// Space, strokes and fixed interaction geometry. Optical path coordinates stay
// with the glyph. Hit testing and painting must import the same measurements.
pub const SPACE_XS: f32 = 2.;
pub const SPACE_SM: f32 = 4.;
pub const SPACE_MD: f32 = 8.;
pub const SPACE_LG: f32 = 12.;
pub const SPACE_XL: f32 = 16.;
pub const RULE: f32 = 1.;
pub const FOCUS_STROKE: f32 = 1.5;
pub const ICON_FINE: f32 = 1.4;
pub const ICON_ACTION: f32 = 2.;
pub const SCROLLBAR_W: f32 = 2.;
pub const MIN_TARGET: f32 = 24.;
pub const COMPACT_W: f32 = 374.;
pub const COMPACT_H: f32 = 60.;
pub const HEADER_CY: f32 = COMPACT_H / 2.;
pub const HEADER_H: f32 = 64.;
pub const MODEL_LEFT: f32 = 70.;
pub const MODEL_HIT_LEFT: f32 = MODEL_LEFT - 7.;
pub const MODEL_TRAILING: f32 = 23.;
pub const EFFORT_GAP: f32 = 10.;
pub const TRANSCRIPT_TOP: f32 = HEADER_H + PANEL_INSET;
pub const TRANSCRIPT_RESERVED: f32 = HEADER_H + RULE + 2. * PANEL_INSET + SPACE_XL;
pub const HEADER_TARGET: f32 = 34.;
pub const EXPAND_RIGHT: f32 = 65.;
pub const CLOSE_RIGHT: f32 = 30.;
pub const CHIP_H: f32 = 26.;
pub const PANEL_INSET: f32 = SPACE_LG;
pub const FIELD_H: f32 = 44.;
pub const FIELD_LEFT: f32 = 56.;
pub const FIELD_RIGHT: f32 = 66.;
pub const FIELD_RADIUS: f32 = FIELD_H / 2.;
pub const SEND_INSET: f32 = PANEL_INSET + FIELD_RADIUS;
pub const SEND_TARGET: f32 = 38.;
pub const CAMERA_LEFT: f32 = 32.;
pub const CAMERA_TARGET: f32 = 30.;
pub const ATTACHMENT_SLOT: f32 = CHIP_H + SPACE_XL;
pub const MENU_TOP: f32 = HEADER_H + 31.;
pub const MENU_ITEM_H: f32 = MENU_ROW_H - SPACE_XS;
pub const MENU_BOTTOM: f32 = 15.;
pub const MENU_BASELINE: f32 = 22.;
pub const FONT_MENU: f32 = 14.5;
pub const FONT_HEADER: f32 = 15.5;
pub const FONT_LABEL: f32 = 14.;
pub const FONT_NOTICE: f32 = 13.;
pub const ALPHA_SELECTION: f32 = 0.28;
pub const ALPHA_ICON_HOVER: f32 = 0.11;
pub const ALPHA_DISABLED: f32 = 0.42;

pub fn panel_width(width: f32) -> f32 {
    use crate::config::{MAX_PANEL_WIDTH, MIN_PANEL_WIDTH};
    width
        .clamp(MIN_PANEL_WIDTH as f32, MAX_PANEL_WIDTH as f32)
        .round()
}

pub mod motion {
    use crate::motion::Ease;
    use std::time::Duration;
    pub const SHOW_MS: f32 = 340.;
    pub const HIDE_MS: f32 = 160.;
    pub const EXPAND_MS: f32 = 360.;
    pub const DRAFT_HANDOFF: f32 = 0.45;
    pub const FIELD_READY: f32 = 0.88;
    pub const HEADER_START: f32 = 0.44;
    #[allow(dead_code)]
    pub const CHIP_START: f32 = 0.55;
    pub const SHOW_CONTENT_START: f32 = 0.71;
    pub const CONTENT_START: f32 = 0.85;
    #[allow(dead_code)]
    pub const STEPS_ARRIVE_DELAY: f32 = 0.04;
    pub const ORB_RADIANS_PER_SEC: f64 = 5.;
    pub const CARET_PERIOD: Duration = Duration::from_millis(530);
    pub const COPIED_HOLD: Duration = Duration::from_millis(1500);
    pub const NOTICE_DURATION: Duration = Duration::from_secs(3);

    /// Header chrome reveal (#08 sequential expand reveal).
    pub fn header_alpha(expand: f32) -> f32 {
        Ease::OutCubic.apply(((expand - HEADER_START) / (1. - HEADER_START)).clamp(0., 1.))
    }

    /// Header divider reveal, starting slightly ahead of the transcript content.
    pub fn divider_alpha(expand: f32) -> f32 {
        Ease::OutCubic.apply(((expand - 0.78) / (0.96 - 0.78)).clamp(0., 1.))
    }

    /// Content reveal during window summon (#01).
    #[allow(dead_code)]
    pub fn show_content_alpha(show: f32) -> f32 {
        Ease::OutCubic
            .apply(((show - SHOW_CONTENT_START) / (1. - SHOW_CONTENT_START)).clamp(0., 1.))
    }

    /// Shared by the divider, transcript, decision bar and both pickers.
    pub fn content_alpha(expand: f32) -> f32 {
        ((expand - CONTENT_START) / (1. - CONTENT_START)).clamp(0., 1.)
    }
}

pub const CODE_HEADER_TINT: f32 = 0.125;
pub const ALPHA_COPIED: f32 = 0.12;
