//! Read the cursor that Slint actually requested after a pointer event.
use i_slint_backend_testing::testing_backend::TestingWindow;
pub use i_slint_core::items::BuiltInMouseCursor as Cursor;
use i_slint_core::{cursor::MouseCursorInner, window::WindowInner};

pub fn current(window: &slint::Window) -> Cursor {
    let adapter = WindowInner::from_pub(window).window_adapter();
    let backend = adapter.internal(i_slint_core::InternalToken).unwrap();
    let tested = (backend as &dyn std::any::Any)
        .downcast_ref::<TestingWindow>()
        .expect("expected Slint testing window");
    match tested.mouse_cursor() {
        MouseCursorInner::BuiltIn(cursor) => cursor,
        other => panic!("expected built-in cursor, got {other:?}"),
    }
}
