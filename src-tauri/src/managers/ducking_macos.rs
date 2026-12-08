//! CoreAudio output attenuation. The saved device and route are checked before
//! every write, so a route change cannot affect a different output.
use std::ffi::{c_char, c_void, CStr};
use std::mem::size_of;
use std::ptr;

#[repr(C)]
struct Address {
    selector: u32,
    scope: u32,
    element: u32,
}
const fn code(s: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*s)
}
const GLOBAL: u32 = code(b"glob");
const OUTPUT: u32 = code(b"outp");
#[cfg_attr(target_os = "macos", link(name = "CoreAudio", kind = "framework"))]
extern "C" {
    fn AudioObjectGetPropertyData(
        object: u32,
        address: *const Address,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
        data: *mut c_void,
    ) -> i32;
    fn AudioObjectSetPropertyData(
        object: u32,
        address: *const Address,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: u32,
        data: *const c_void,
    ) -> i32;
    fn AudioObjectIsPropertySettable(
        object: u32,
        address: *const Address,
        settable: *mut u8,
    ) -> i32;
    fn AudioObjectHasProperty(object: u32, address: *const Address) -> u8;
}
#[cfg_attr(target_os = "macos", link(name = "CoreFoundation", kind = "framework"))]
extern "C" {
    fn CFRelease(value: *const c_void);
    fn CFStringGetLength(value: *const c_void) -> isize;
    fn CFStringGetMaximumSizeForEncoding(length: isize, encoding: u32) -> isize;
    fn CFStringGetCString(
        value: *const c_void,
        buffer: *mut c_char,
        size: isize,
        encoding: u32,
    ) -> u8;
}
fn address(selector: u32, scope: u32, element: u32) -> Address {
    Address {
        selector,
        scope,
        element,
    }
}
fn get<T: Copy + Default>(device: u32, address: &Address) -> Option<T> {
    let mut value = T::default();
    let mut size = size_of::<T>() as u32;
    // SAFETY: property types at each call site match T and the buffer size.
    let result = unsafe {
        AudioObjectGetPropertyData(
            device,
            address,
            0,
            ptr::null(),
            &mut size,
            &mut value as *mut T as *mut c_void,
        )
    };
    (result == 0 && size == size_of::<T>() as u32).then_some(value)
}
fn uid(device: u32) -> Option<String> {
    let mut string: *const c_void = ptr::null();
    let mut size = size_of::<*const c_void>() as u32;
    let addr = address(code(b"uid "), GLOBAL, 0);
    // SAFETY: CoreAudio returns an owned CFStringRef for this property.
    let status = unsafe {
        AudioObjectGetPropertyData(
            device,
            &addr,
            0,
            ptr::null(),
            &mut size,
            &mut string as *mut _ as *mut c_void,
        )
    };
    if status != 0 || size != size_of::<*const c_void>() as u32 || string.is_null() {
        return None;
    }
    let result = unsafe {
        let max = CFStringGetMaximumSizeForEncoding(CFStringGetLength(string), 0x08000100);
        let result = if (0..=1_000_000).contains(&max) {
            let mut buffer = vec![0u8; max as usize + 1];
            if CFStringGetCString(
                string,
                buffer.as_mut_ptr() as *mut c_char,
                buffer.len() as isize,
                0x08000100,
            ) != 0
            {
                CStr::from_ptr(buffer.as_ptr() as *const c_char)
                    .to_str()
                    .ok()
                    .map(str::to_owned)
            } else {
                None
            }
        } else {
            None
        };
        CFRelease(string);
        result
    };
    result
}
#[derive(Debug, Clone, PartialEq)]
struct Identity {
    id: u32,
    uid: String,
    route: Option<u32>,
}
fn identity(id: u32) -> Option<Identity> {
    let transport: u32 = get(id, &address(code(b"tran"), GLOBAL, 0))?;
    // Built-in speaker and headphone outputs can share an AudioDeviceID.
    let route = if transport == code(b"bltn") {
        Some(get(id, &address(code(b"ssrc"), OUTPUT, 0))?)
    } else {
        None
    };
    Some(Identity {
        id,
        uid: uid(id)?,
        route,
    })
}
fn writable(id: u32, element: u32) -> bool {
    let addr = address(code(b"volm"), OUTPUT, element);
    let mut settable = 0u8;
    // SAFETY: addr and settable are valid for the duration of both calls.
    unsafe {
        AudioObjectHasProperty(id, &addr) != 0
            && AudioObjectIsPropertySettable(id, &addr, &mut settable) == 0
            && settable != 0
    }
}
fn volume(id: u32, element: u32) -> Option<f32> {
    let v: f32 = get(id, &address(code(b"volm"), OUTPUT, element))?;
    (v.is_finite() && (0.0..=1.0).contains(&v)).then_some(v)
}
fn set_volume(id: u32, element: u32, value: f32) -> bool {
    let addr = address(code(b"volm"), OUTPUT, element);
    // SAFETY: scalar volume is a Float32 and addr describes that property.
    unsafe {
        AudioObjectSetPropertyData(
            id,
            &addr,
            0,
            ptr::null(),
            size_of::<f32>() as u32,
            &value as *const _ as *const c_void,
        ) == 0
    }
}
#[derive(Debug)]
struct Control {
    element: u32,
    original: f32,
    applied: Option<f32>,
}
#[derive(Debug)]
pub(super) struct Ducking {
    identity: Identity,
    controls: Vec<Control>,
}
impl Ducking {
    pub(super) fn apply(percent: u8) -> Option<Self> {
        if percent > 100 {
            return None;
        }
        let id = get(1, &address(code(b"dOut"), GLOBAL, 0))?;
        let identity = identity(id)?;
        let transport: u32 = get(id, &address(code(b"tran"), GLOBAL, 0))?;
        if !((transport == code(b"bltn") && identity.route == Some(code(b"hdpn")))
            || transport == code(b"blue")
            || transport == code(b"blea"))
        {
            return None;
        }
        // A missing mute property means the device has no mute control.
        let mute = address(code(b"mute"), OUTPUT, 0);
        if unsafe { AudioObjectHasProperty(id, &mute) } != 0 && get::<u32>(id, &mute)? != 0 {
            return None;
        }
        let elements = if writable(id, 0) {
            vec![0]
        } else {
            let channels: [u32; 2] = get(id, &address(code(b"dch2"), OUTPUT, 0))?;
            if channels[0] == 0
                || channels[1] == 0
                || channels[0] == channels[1]
                || !channels.iter().all(|&c| writable(id, c))
            {
                return None;
            }
            channels.to_vec()
        };
        let mut controls = Vec::new();
        for element in elements {
            let original = volume(id, element)?;
            controls.push(Control {
                element,
                original,
                applied: Some(original * f32::from(percent) / 100.0),
            });
        }
        if controls.iter().all(|c| c.applied == Some(c.original)) {
            return None;
        }
        let mut duck = Self {
            identity,
            controls: Vec::new(),
        };
        for mut control in controls {
            if !identity_for(&duck.identity) {
                duck.restore_controls();
                return (!duck.controls.is_empty()).then_some(duck);
            }
            let requested = control.applied.unwrap();
            let success = set_volume(id, control.element, requested);
            // A failed set may still have changed the hardware. Read twice to
            // tolerate a transient failure and capture hardware quantization.
            let actual = volume(id, control.element).or_else(|| volume(id, control.element));
            control.applied = actual;
            if actual.is_none() {
                log::warn!("Could not confirm headphone volume after a write; preserving later changes on restore");
                duck.controls.push(control);
                duck.restore_controls();
                return Some(duck);
            }
            if success || actual != Some(control.original) {
                duck.controls.push(control);
            }
            if !success {
                duck.restore_controls();
                return (!duck.controls.is_empty()).then_some(duck);
            }
        }
        Some(duck)
    }
    fn restore_controls(&mut self) {
        self.controls.retain(|c| {
            if !identity_for(&self.identity) {
                return true;
            }
            let Some(current) = volume(self.identity.id, c.element) else {
                return true;
            };
            let Some(applied) = c.applied else {
                // Without a confirmed baseline there is no safe way to tell a
                // later manual adjustment from hardware quantization.
                return true;
            };
            if current != applied {
                return false;
            }
            !set_volume(self.identity.id, c.element, c.original)
        });
    }
    pub(super) fn restore(mut self) {
        self.restore_controls();
        if !self.controls.is_empty() {
            self.restore_controls();
        }
        if !self.controls.is_empty() {
            log::warn!("Could not restore headphone output volume");
        }
    }
}
fn identity_for(expected: &Identity) -> bool {
    identity(expected.id).as_ref() == Some(expected)
}

#[cfg(all(test, not(target_os = "macos")))]
#[path = "ducking_macos_tests.rs"]
mod tests;
