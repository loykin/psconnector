//! Commands to a controller on a USB interface of its own, through Apple's IOUSBHost framework (loaded when there is
//! such a controller).

use std::ffi::{CStr, c_char, c_void};
use std::ptr::null_mut;

use block2::Block;
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{AnyThread, msg_send};
use objc2_foundation::{NSMutableData, NSNumber, NSString};

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOServiceMatching(name: *const c_char) -> *mut c_void;
    /// Takes over `matching`
    fn IOServiceGetMatchingServices(port: u32, matching: *mut c_void, found: *mut u32) -> i32;
    fn IOIteratorNext(iterator: u32) -> u32;
    fn IOObjectRelease(object: u32) -> i32;
    fn IORegistryEntryCreateCFProperty(
        entry: u32,
        key: *const c_void,
        allocator: *const c_void,
        options: u32,
    ) -> *mut NSNumber;
}

/// An IOKit object, released when dropped.
struct Service(u32);

impl Drop for Service {
    fn drop(&mut self) {
        // SAFETY: this owns the reference
        unsafe { IOObjectRelease(self.0) };
    }
}

fn number(service: &Service, key: &str) -> Option<i32> {
    let key = NSString::from_str(key);
    // SAFETY: NSString and NSNumber are CFString and CFNumber; the property is a number and the caller's to release
    unsafe {
        let v = IORegistryEntryCreateCFProperty(service.0, Retained::as_ptr(&key).cast(), std::ptr::null(), 0);
        Retained::from_raw(v).map(|n| n.as_i32())
    }
}

fn find(vendor: u16, product: u16, interface: u8) -> Option<Service> {
    let mut all = 0;
    // SAFETY: plain IOKit calls; what they return is released
    unsafe {
        if IOServiceGetMatchingServices(0, IOServiceMatching(c"IOUSBHostInterface".as_ptr()), &mut all) != 0 {
            return None;
        }
        let all = Service(all);
        let services = std::iter::from_fn(|| Some(IOIteratorNext(all.0)).filter(|s| *s != 0).map(Service));
        for s in services {
            let is = |key, v: i32| number(&s, key) == Some(v);
            if is("idVendor", vendor.into())
                && is("idProduct", product.into())
                && is("bInterfaceNumber", interface.into())
            {
                return Some(s);
            }
        }
    }
    None
}

/// Sends each command and waits for its reply. None if the interface cannot be used or a command does not arrive.
pub(crate) fn exchange(vendor: u16, product: u16, interface: u8, commands: &[&[u8]]) -> Option<Vec<Vec<u8>>> {
    const PATH: &CStr = c"/System/Library/Frameworks/IOUSBHost.framework/IOUSBHost";
    let service = find(vendor, product, interface)?;
    // SAFETY: loads a framework of the system; then its documented calls, with the types it declares
    unsafe {
        if libc::dlopen(PATH.as_ptr(), libc::RTLD_LAZY).is_null() {
            return None;
        }
        let class = AnyClass::get(c"IOUSBHostInterface")?;
        let (queue, error): (*mut AnyObject, *mut *mut AnyObject) = (null_mut(), null_mut());
        let interest: Option<&Block<dyn Fn()>> = None;
        let new: Allocated<AnyObject> = msg_send![class, alloc];
        let usb: Option<Retained<AnyObject>> = msg_send![
            new, initWithIOService: service.0, options: 0usize, queue: queue, error: error, interestHandler: interest
        ];
        let usb = usb?;
        let pipe = |from: usize| {
            (1..16usize).find_map(|n| {
                let p: Option<Retained<AnyObject>> = msg_send![&usb, copyPipeWithAddress: n | from, error: error];
                p
            })
        };
        let replies = pipe(0).zip(pipe(0x80)).and_then(|(out, back)| {
            let mut replies = Vec::new();
            for command in commands {
                let data = NSMutableData::from_vec(command.to_vec());
                let mut done = 0usize;
                let sent: bool = msg_send![
                    &out, sendIORequestWithData: &*data, bytesTransferred: &mut done, completionTimeout: 1.0f64,
                    error: error
                ];
                if !sent {
                    return None;
                }
                replies.push(reply(&back));
            }
            Some(replies)
        });
        let _: () = msg_send![&usb, destroy];
        replies
    }
}

/// What the pad answers, in packets of 64 bytes until one that is not full; empty if it does not.
unsafe fn reply(pipe: &AnyObject) -> Vec<u8> {
    const PACKET: usize = 64;
    const LONGEST: usize = 0x50;
    let mut all = Vec::new();
    while all.len() < LONGEST {
        let data = NSMutableData::initWithLength(NSMutableData::alloc(), PACKET);
        let Some(data) = data else { break };
        let (mut got, error): (usize, *mut *mut AnyObject) = (0, null_mut());
        let ok: bool = unsafe {
            msg_send![
                pipe, sendIORequestWithData: &*data, bytesTransferred: &mut got, completionTimeout: 0.2f64,
                error: error
            ]
        };
        if !ok {
            break;
        }
        all.extend_from_slice(&data.to_vec()[..got.min(PACKET)]);
        if got < PACKET {
            break;
        }
    }
    all
}
