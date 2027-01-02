//! Commands for a controller on a USB interface beside its HID one, through WinUSB. Windows gives such an interface to
//! that driver by itself where the pad asks for it, as the Switch 2 Pro does.

use std::time::Duration;

use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_GETIDLIST_FILTER_ENUMERATOR, CM_GETIDLIST_FILTER_PRESENT,
    CM_Get_Device_ID_List_SizeW, CM_Get_Device_ID_ListW, CM_Get_Device_Interface_List_SizeW,
    CM_Get_Device_Interface_ListW, CR_SUCCESS,
};
use windows::Win32::Devices::Usb::{
    PIPE_TRANSFER_TIMEOUT, WINUSB_INTERFACE_HANDLE, WINUSB_PIPE_INFORMATION, WinUsb_Free, WinUsb_Initialize,
    WinUsb_QueryPipe, WinUsb_ReadPipe, WinUsb_SetPipePolicy, WinUsb_WritePipe,
};
use windows::Win32::Foundation::{ERROR_SUCCESS, GENERIC_READ, GENERIC_WRITE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_MULTI_SZ, RRF_RT_REG_SZ, RegGetValueW};
use windows::core::{GUID, HSTRING, Owned, w};

/// The first of the strings in a list that Windows wrote.
fn first(list: &[u16]) -> Option<HSTRING> {
    let end = list.iter().position(|&c| c == 0)?;
    (end > 0).then(|| HSTRING::from_wide(&list[..end]))
}

/// The path that opens this interface of the pad.
fn find(vendor: u16, product: u16, interface: u8) -> Option<HSTRING> {
    let kind = HSTRING::from(format!("USB\\VID_{vendor:04X}&PID_{product:04X}&MI_{interface:02X}"));
    let which = CM_GETIDLIST_FILTER_ENUMERATOR | CM_GETIDLIST_FILTER_PRESENT;
    // SAFETY: each call writes at most the length of the buffer it is given
    unsafe {
        let mut len = 0;
        if CM_Get_Device_ID_List_SizeW(&mut len, &kind, which) != CR_SUCCESS {
            return None;
        }
        let mut ids = vec![0; len as usize];
        if CM_Get_Device_ID_ListW(&kind, &mut ids, which) != CR_SUCCESS {
            return None;
        }
        let device = first(&ids)?;

        // the pad names the class under which programs find it
        let key = HSTRING::from(format!("SYSTEM\\CurrentControlSet\\Enum\\{device}\\Device Parameters"));
        let class = [w!("DeviceInterfaceGUID"), w!("DeviceInterfaceGUIDs")].into_iter().find_map(|name| {
            let mut text = [0u16; 128];
            let mut size = size_of_val(&text) as u32;
            let kinds = RRF_RT_REG_SZ | RRF_RT_REG_MULTI_SZ;
            let to = Some(text.as_mut_ptr().cast());
            let got = RegGetValueW(HKEY_LOCAL_MACHINE, &key, name, kinds, None, to, Some(&mut size));
            let text = (got == ERROR_SUCCESS).then(|| first(&text))??.to_string();
            GUID::try_from(text.trim_matches(['{', '}'])).ok()
        })?;

        let present = CM_GET_DEVICE_INTERFACE_LIST_PRESENT;
        if CM_Get_Device_Interface_List_SizeW(&mut len, &class, &device, present) != CR_SUCCESS {
            return None;
        }
        let mut paths = vec![0; len as usize];
        if CM_Get_Device_Interface_ListW(&class, &device, &mut paths, present) != CR_SUCCESS {
            return None;
        }
        first(&paths)
    }
}

/// An interface that is open, and its pipes to the pad and back.
struct Usb {
    handle: WINUSB_INTERFACE_HANDLE,
    out: u8,
    back: u8,
}

impl Usb {
    /// `file` has to stay open longer than this.
    fn new(file: windows::Win32::Foundation::HANDLE) -> windows::core::Result<Self> {
        let mut usb = Self { handle: WINUSB_INTERFACE_HANDLE::default(), out: 0, back: 0 };
        // SAFETY: WinUSB's calls on a file that is open
        unsafe {
            WinUsb_Initialize(file, &mut usb.handle)?;
            let mut pipe = WINUSB_PIPE_INFORMATION::default();
            for i in 0.. {
                if WinUsb_QueryPipe(usb.handle, 0, i, &mut pipe).is_err() {
                    break;
                }
                let of = if pipe.PipeId & 0x80 == 0 { &mut usb.out } else { &mut usb.back };
                if *of == 0 {
                    *of = pipe.PipeId;
                }
            }
            for (pipe, ms) in [(usb.out, 1000u32), (usb.back, 200)] {
                let size = size_of_val(&ms) as u32;
                WinUsb_SetPipePolicy(usb.handle, pipe, PIPE_TRANSFER_TIMEOUT, size, (&raw const ms).cast())?;
            }
        }
        Ok(usb)
    }

    /// What the pad answers, in packets of 64 bytes until one that is not full; empty if it does not.
    fn reply(&self) -> Vec<u8> {
        const LONGEST: usize = 0x50;
        let mut all = Vec::new();
        while all.len() < LONGEST {
            let (mut packet, mut got) = ([0; 64], 0);
            // SAFETY: waits until the packet is there or its time is up
            let read = unsafe { WinUsb_ReadPipe(self.handle, self.back, Some(&mut packet), Some(&mut got), None) };
            if read.is_err() {
                break;
            }
            all.extend_from_slice(&packet[..got as usize]);
            if (got as usize) < packet.len() {
                break;
            }
        }
        all
    }
}

impl Drop for Usb {
    fn drop(&mut self) {
        if !self.handle.0.is_null() {
            // SAFETY: opened by `new`, and not used after this
            let _ = unsafe { WinUsb_Free(self.handle) };
        }
    }
}

/// Sends each command and waits for its reply. None if the interface cannot be used or a command does not arrive.
pub(crate) fn exchange(vendor: u16, product: u16, interface: u8, commands: &[&[u8]]) -> Option<Vec<Vec<u8>>> {
    // a pad that was just connected has its HID interface first
    let path = (0..10).find_map(|i| {
        if i > 0 {
            std::thread::sleep(Duration::from_millis(100));
        }
        find(vendor, product, interface)
    })?;
    let all = || -> windows::core::Result<_> {
        let (access, share) = (GENERIC_READ.0 | GENERIC_WRITE.0, FILE_SHARE_READ | FILE_SHARE_WRITE);
        // SAFETY: opens the path that Windows gave; `file` closes it, after `usb` is gone
        let file =
            unsafe { Owned::new(CreateFileW(&path, access, share, None, OPEN_EXISTING, FILE_FLAG_OVERLAPPED, None)?) };
        let usb = Usb::new(*file)?;
        let mut replies = Vec::new();
        for command in commands {
            let mut sent = 0;
            // SAFETY: returns once the command is sent or its time is up; it writes the length, which it has to be given
            unsafe { WinUsb_WritePipe(usb.handle, usb.out, command, Some(&mut sent), None)? };
            replies.push(usb.reply());
        }
        Ok(replies)
    };
    all().inspect_err(|e| log::warn!("USB commands for a controller: {e}")).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pad_that_is_not_there_is_not_found() {
        assert!(find(0xFFFF, 0xFFFF, 1).is_none());
    }
}
