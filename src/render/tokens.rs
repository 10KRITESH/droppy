// Row heights & vertical spacing (logical px)
pub const TRANSCRIPT_ROW_H: f32 = 21.;
pub const CODE_ROW_H: f32 = 19.;
pub const APPROVAL_ROW_H: f32 = 18.;
pub const DRAFT_ROW_H: f32 = crate::ui::ROW;
pub const MENU_ROW_H: f32 = 36.;

// Layout & timing
pub const RESIZE_MS: f32 = 375.;
pub const STREAM_THROTTLE: std::time::Duration = std::time::Duration::from_millis(50);
pub const CODE_PAD: f32 = 3.;
pub const COPY_ICON_SIZE: f32 = 24.;
pub const APPROVAL_BAR_MIN_W_ALWAYS: f32 = 300.;

// Font sizes (logical px; prefer the explicit `Weight` API in `label_weight`/`fitted_weight`)
pub const FONT_COMPOSER: f32 = 16.;
pub const FONT_BODY: f32 = 15.;
pub const FONT_CODE: f32 = 13.5;
pub const FONT_SMALL: f32 = 12.5;
pub const FONT_META: f32 = 12.;
pub const FONT_PILL: f32 = 12.2;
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
pub const ALPHA_DIM: f32 = 0.62;
