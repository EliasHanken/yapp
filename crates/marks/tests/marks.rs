use std::time::Duration;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::time::Instant;

#[test]
fn time_since_process_start_is_plausible_and_monotonic() {
    // Windows has no OS process-start time, so there it counts from the first call.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let entered = Instant::now();
    let a = yapp_marks::since_process_start();
    std::thread::sleep(Duration::from_millis(20));
    let b = yapp_marks::since_process_start();
    // Counting from the first call may come out as zero: the clock has coarse steps.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    assert!(a > Duration::ZERO, "{a:?}");
    assert!(a < Duration::from_secs(600), "{a:?}");
    assert!(b >= a + Duration::from_millis(15), "{a:?} then {b:?}");
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    assert!(
        b >= entered.elapsed(),
        "the OS start precedes this test function: {b:?} vs {:?}",
        entered.elapsed()
    );
}

#[test]
fn mark_line_format() {
    assert_eq!(
        yapp_marks::format_mark("interactive", Duration::from_nanos(412_345_678)),
        "YAPP_MARK interactive 412345678"
    );
}
