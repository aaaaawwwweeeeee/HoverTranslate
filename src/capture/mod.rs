pub mod coordinator;
pub mod ocr_provider;
pub mod screen_capturer;
pub mod selection;
pub mod uia_provider;
pub mod word_selector;

pub use coordinator::{
    capture_at, capture_screenshot, capture_selection, CaptureContext, CaptureFailure,
};
