use std::time::Duration;
use time_reminder::overlay::{AnimationState, OverlayWindow};

#[test]
fn test_overlay_creation_and_reposition() {
    let overlay = OverlayWindow::new("top-right", 4);
    assert!(overlay.is_ok());
    let mut overlay = overlay.unwrap();
    overlay.reposition();
    assert_eq!(overlay.anim_state(), AnimationState::Hidden);
    assert!(!overlay.is_animating());
}

#[test]
fn test_overlay_slide_animation_lifecycle() {
    let mut overlay = OverlayWindow::new("top-right", 1).expect("Failed to create overlay");
    assert_eq!(overlay.anim_state(), AnimationState::Hidden);

    // Trigger overlay notification -> starts SlideIn
    overlay.trigger("10:45", "PM", "01H 30M");
    assert!(overlay.is_visible());
    assert!(overlay.is_animating());
    match overlay.anim_state() {
        AnimationState::SlideIn { .. } => {}
        other => panic!("Expected SlideIn state, found {:?}", other),
    }

    // Step through SlideIn (350ms)
    std::thread::sleep(Duration::from_millis(350));
    overlay.update();
    match overlay.anim_state() {
        AnimationState::Hold { .. } => {}
        other => panic!("Expected Hold state after slide-in, found {:?}", other),
    }

    // Step through Hold (1050ms)
    std::thread::sleep(Duration::from_millis(1050));
    overlay.update();
    match overlay.anim_state() {
        AnimationState::SlideOut { .. } => {}
        other => panic!("Expected SlideOut state after hold, found {:?}", other),
    }

    // Step through SlideOut (300ms)
    std::thread::sleep(Duration::from_millis(300));
    let still_active = overlay.update();
    assert!(!still_active);
    assert_eq!(overlay.anim_state(), AnimationState::Hidden);
    assert!(!overlay.is_visible());
    assert!(!overlay.is_animating());
}

#[test]
fn test_overlay_preview_lifecycle() {
    let mut overlay = OverlayWindow::new("top-right", 4).expect("Failed to create overlay");
    assert_eq!(overlay.anim_state(), AnimationState::Hidden);
    assert!(!overlay.is_visible());
    assert!(!overlay.is_animating());

    let (x, y, _) = overlay.calculate_positions();
    println!("Initial calculate_positions: x={}, y={}", x, y);

    // Show preview: must be in Preview state, visible, not animating (stationary)
    overlay.show_preview("10:45", "PM", "01H 30M", "top-left");
    assert_eq!(overlay.anim_state(), AnimationState::Preview);
    assert!(overlay.is_visible());
    assert!(!overlay.is_animating()); // Preview is stationary, 0% CPU ticks

    let (x, y, _) = overlay.calculate_positions();
    println!("After top-left show_preview: x={}, y={}", x, y);

    // update() returns false (zero timer ticks needed during preview)
    let needs_anim = overlay.update();
    assert!(!needs_anim);

    // Position updates dynamically
    overlay.show_preview("22:45", "", "02H 15M", "top-center");
    assert_eq!(overlay.anim_state(), AnimationState::Preview);
    assert!(overlay.is_visible());
    assert!(!overlay.is_animating());

    let (x, y, _) = overlay.calculate_positions();
    println!("After top-center show_preview: x={}, y={}", x, y);

    // Hide preview: transitions to Hidden
    overlay.hide();
    assert_eq!(overlay.anim_state(), AnimationState::Hidden);
    assert!(!overlay.is_visible());
    assert!(!overlay.is_animating());
}

#[test]
fn test_validate_pixel_buffer_rejects_invalid_and_accepts_valid() {
    use time_reminder::overlay::validate_pixel_buffer;
    use time_reminder::renderer::PixelBuffer;

    // Oversized data
    let oversized = PixelBuffer {
        width: 2,
        height: 2,
        data: vec![0; 5],
    };
    assert_eq!(validate_pixel_buffer(&oversized), None);

    // Undersized data
    let undersized = PixelBuffer {
        width: 2,
        height: 2,
        data: vec![0; 3],
    };
    assert_eq!(validate_pixel_buffer(&undersized), None);

    // Zero width or height
    let zero_w = PixelBuffer {
        width: 0,
        height: 4,
        data: Vec::new(),
    };
    let zero_h = PixelBuffer {
        width: 4,
        height: 0,
        data: Vec::new(),
    };
    assert_eq!(validate_pixel_buffer(&zero_w), None);
    assert_eq!(validate_pixel_buffer(&zero_h), None);

    // Overflowing dimensions (usize::MAX and > i32::MAX)
    let overflow_usize = PixelBuffer {
        width: usize::MAX,
        height: 2,
        data: Vec::new(),
    };
    let over_i32 = PixelBuffer {
        width: (i32::MAX as usize) + 1,
        height: 1,
        data: Vec::new(),
    };
    assert_eq!(validate_pixel_buffer(&overflow_usize), None);
    assert_eq!(validate_pixel_buffer(&over_i32), None);

    // Valid buffer
    let valid = PixelBuffer::new(4, 3, 0xFF000000);
    assert_eq!(validate_pixel_buffer(&valid), Some((4, 3, 4 * 3 * 4)));
}
