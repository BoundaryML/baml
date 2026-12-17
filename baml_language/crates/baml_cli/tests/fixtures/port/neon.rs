#[cfg(not(all(target_arch = "aarch64", target_os = "macos", target_feature = "neon")))]
compile_error!("expected Apple Silicon host cfg");

use std::arch::aarch64::*;

fn load(data: &[u8; 16]) -> uint8x16_t {
    // SAFETY: data contains exactly the 16 readable bytes required by vld1q.
    unsafe { vld1q_u8(data.as_ptr()) }
}

#[test]
fn search_mask() {
    let input = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 255];
    let bytes = load(&input);
    let mask = unsafe { vceqq_u8(bytes, vdupq_n_u8(255)) };
    assert_eq!(unsafe { vgetq_lane_u8::<0>(mask) }, 0);
    assert_eq!(unsafe { vgetq_lane_u8::<15>(mask) }, 255);
    assert_eq!(unsafe { vmaxvq_u8(vandq_u8(mask, bytes)) }, 255);
    assert_eq!(unsafe { vminvq_u8(vorrq_u8(bytes, vdupq_n_u8(1))) }, 1);
}

#[test]
fn byte_literals() {
    let text = load(b"0123456789abcdef");
    let digits = load(&[b'0'; 16]);
    assert_eq!(unsafe { vgetq_lane_u8::<15>(text) }, b'f');
    assert_eq!(unsafe { vgetq_lane_u8::<9>(vsubq_u8(text, digits)) }, 9);
}

#[test]
fn wrapping_arithmetic() {
    let x = load(&[255, 0, 128, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13]);
    let two = unsafe { vdupq_n_u8(2) };
    assert_eq!(unsafe { vgetq_lane_u8::<0>(vaddq_u8(x, two)) }, 1);
    assert_eq!(unsafe { vgetq_lane_u8::<1>(vsubq_u8(x, two)) }, 254);
    assert_eq!(unsafe { vgetq_lane_u8::<2>(vmulq_u8(x, two)) }, 0);
    assert_eq!(unsafe { vaddvq_u8(x) }, 218);
}

#[test]
fn unsigned_comparisons() {
    let x = load(&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 128, 255]);
    let pivot = unsafe { vdupq_n_u8(128) };
    assert_eq!(unsafe { vgetq_lane_u8::<15>(vcgtq_u8(x, pivot)) }, 255);
    assert_eq!(unsafe { vgetq_lane_u8::<14>(vcleq_u8(x, pivot)) }, 255);
    assert_eq!(
        unsafe { vminvq_u8(veorq_u8(vcltq_u8(x, pivot), vcgeq_u8(x, pivot))) },
        255
    );
    assert_eq!(unsafe { vmaxvq_u8(vminq_u8(x, vmaxq_u8(x, pivot))) }, 255);
}
