use super::*;
use std::sync::Mutex;

struct Device {
    id: u32,
    uid: &'static [u8],
    route: u32,
    muted: bool,
    master: bool,
    channels: [f32; 3],
    fail_write: Option<u32>,
    fail_read: Option<u32>,
    quantize: bool,
    post_read_failures: u8,
    reads_to_fail: u8,
    change_on_error: bool,
}
static DEVICE: Mutex<Device> = Mutex::new(Device {
    id: 2,
    uid: b"device\0",
    route: code(b"hdpn"),
    muted: false,
    master: false,
    channels: [0.8, 0.8, 0.4],
    fail_write: None,
    fail_read: None,
    quantize: false,
    post_read_failures: 0,
    reads_to_fail: 0,
    change_on_error: false,
});
unsafe fn put<T: Copy>(out: *mut c_void, size: *mut u32, value: T) -> i32 {
    if *size < size_of::<T>() as u32 {
        return -1;
    }
    *(out as *mut T) = value;
    *size = size_of::<T>() as u32;
    0
}
#[no_mangle]
unsafe extern "C" fn AudioObjectGetPropertyData(
    id: u32,
    a: *const Address,
    _: u32,
    _: *const c_void,
    size: *mut u32,
    out: *mut c_void,
) -> i32 {
    let mut d = DEVICE.lock().unwrap();
    let a = &*a;
    if id == 1 && a.selector == code(b"dOut") {
        return put(out, size, d.id);
    }
    if id != d.id {
        return -1;
    }
    match a.selector {
        x if x == code(b"tran") => put(out, size, code(b"bltn")),
        x if x == code(b"ssrc") => put(out, size, d.route),
        x if x == code(b"uid ") => put(out, size, d.uid.as_ptr() as *const c_void),
        x if x == code(b"mute") => put(out, size, u32::from(d.muted)),
        x if x == code(b"dch2") => put(out, size, [1u32, 2]),
        x if x == code(b"volm") => {
            if d.reads_to_fail > 0 {
                d.reads_to_fail -= 1;
                return -1;
            }
            if d.fail_read == Some(a.element) {
                d.fail_read = None;
                return -1;
            }
            put(out, size, d.channels[a.element as usize])
        }
        _ => -1,
    }
}
#[no_mangle]
unsafe extern "C" fn AudioObjectHasProperty(_: u32, _: *const Address) -> u8 {
    1
}
#[no_mangle]
unsafe extern "C" fn AudioObjectIsPropertySettable(
    _: u32,
    a: *const Address,
    result: *mut u8,
) -> i32 {
    let d = DEVICE.lock().unwrap();
    *result = u8::from((*a).element != 0 || d.master);
    0
}
#[no_mangle]
unsafe extern "C" fn AudioObjectSetPropertyData(
    id: u32,
    a: *const Address,
    _: u32,
    _: *const c_void,
    _: u32,
    data: *const c_void,
) -> i32 {
    let mut d = DEVICE.lock().unwrap();
    let element = (*a).element;
    if id != d.id {
        return -1;
    }
    let failed = d.fail_write == Some(element);
    if failed {
        d.fail_write = None;
        if !d.change_on_error {
            return -1;
        }
    }
    let value = *(data as *const f32);
    d.channels[element as usize] = if d.quantize {
        (value * 100.0).round() / 100.0
    } else {
        value
    };
    d.reads_to_fail = d.post_read_failures;
    d.post_read_failures = 0;
    if failed {
        -1
    } else {
        0
    }
}
#[no_mangle]
unsafe extern "C" fn CFRelease(_: *const c_void) {}
#[no_mangle]
unsafe extern "C" fn CFStringGetLength(s: *const c_void) -> isize {
    CStr::from_ptr(s as *const c_char).to_bytes().len() as isize
}
#[no_mangle]
unsafe extern "C" fn CFStringGetMaximumSizeForEncoding(n: isize, _: u32) -> isize {
    n * 4
}
#[no_mangle]
unsafe extern "C" fn CFStringGetCString(
    s: *const c_void,
    out: *mut c_char,
    size: isize,
    _: u32,
) -> u8 {
    let bytes = CStr::from_ptr(s as *const c_char).to_bytes_with_nul();
    if bytes.len() > size as usize {
        return 0;
    }
    ptr::copy_nonoverlapping(bytes.as_ptr(), out as *mut u8, bytes.len());
    1
}
fn reset() {
    *DEVICE.lock().unwrap() = Device {
        id: 2,
        uid: b"device\0",
        route: code(b"hdpn"),
        muted: false,
        master: false,
        channels: [0.8, 0.8, 0.4],
        fail_write: None,
        fail_read: None,
        quantize: false,
        post_read_failures: 0,
        reads_to_fail: 0,
        change_on_error: false,
    };
}
#[test]
fn lifecycle_with_simulated_coreaudio() {
    reset();
    let duck = Ducking::apply(25).unwrap();
    assert_eq!(DEVICE.lock().unwrap().channels, [0.8, 0.2, 0.1]);
    duck.restore();
    assert_eq!(DEVICE.lock().unwrap().channels, [0.8, 0.8, 0.4]);
    reset();
    DEVICE.lock().unwrap().master = true;
    let duck = Ducking::apply(25).unwrap();
    assert_eq!(DEVICE.lock().unwrap().channels[0], 0.2);
    duck.restore();
    reset();
    let duck = Ducking::apply(25).unwrap();
    DEVICE.lock().unwrap().channels[1] = 0.3;
    duck.restore();
    assert_eq!(DEVICE.lock().unwrap().channels[1], 0.3);
    for field in 0..3 {
        reset();
        let duck = Ducking::apply(25).unwrap();
        {
            let mut d = DEVICE.lock().unwrap();
            match field {
                0 => d.id = 3,
                1 => d.uid = b"other\0",
                _ => d.route = code(b"spkr"),
            }
        };
        duck.restore();
        assert_eq!(DEVICE.lock().unwrap().channels[1], 0.2);
    }
    reset();
    DEVICE.lock().unwrap().fail_write = Some(2);
    assert!(Ducking::apply(25).is_none());
    assert_eq!(DEVICE.lock().unwrap().channels[1], 0.8);
    reset();
    DEVICE.lock().unwrap().fail_read = Some(1);
    assert!(Ducking::apply(25).is_none());
    reset();
    DEVICE.lock().unwrap().muted = true;
    assert!(Ducking::apply(25).is_none());
    reset();
    assert!(Ducking::apply(101).is_none());
    assert!(Ducking::apply(100).is_none());
    let duck = Ducking::apply(0).unwrap();
    duck.restore();
    reset();
    DEVICE.lock().unwrap().quantize = true;
    let duck = Ducking::apply(33).unwrap();
    duck.restore();
    assert_eq!(DEVICE.lock().unwrap().channels, [0.8, 0.8, 0.4]);
    // The first read after a quantized write fails, then the retry captures
    // the actual value and restoration succeeds.
    reset();
    {
        let mut d = DEVICE.lock().unwrap();
        d.quantize = true;
        d.post_read_failures = 1;
    }
    let duck = Ducking::apply(33).unwrap();
    duck.restore();
    assert_eq!(DEVICE.lock().unwrap().channels, [0.8, 0.8, 0.4]);
    // An error return does not guarantee the hardware was unchanged.
    reset();
    {
        let mut d = DEVICE.lock().unwrap();
        d.quantize = true;
        d.fail_write = Some(2);
        d.change_on_error = true;
    }
    assert!(Ducking::apply(33).is_none());
    assert_eq!(DEVICE.lock().unwrap().channels, [0.8, 0.8, 0.4]);
    // Persistent uncertainty is retained, and a manual change is not overwritten.
    reset();
    {
        let mut d = DEVICE.lock().unwrap();
        d.post_read_failures = 2;
    }
    let duck = Ducking::apply(25).unwrap();
    DEVICE.lock().unwrap().channels[1] = 0.3;
    duck.restore();
    assert_eq!(DEVICE.lock().unwrap().channels[1], 0.3);
}
