//! A mount's device number can change on reboot. Keep it for live descriptor
//! checks, but persist the volume UUID and the directory's file number.
use super::{verify, Action};
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;

pub(crate) fn volume_uuid(directory: &File) -> io::Result<Option<u128>> {
    let mut attrs = libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: 0,
        volattr: libc::ATTR_VOL_INFO | libc::ATTR_VOL_UUID,
        dirattr: 0,
        fileattr: 0,
        forkattr: 0,
    };
    // fgetattrlist returns a native u32 byte count followed by the requested UUID.
    #[repr(C)]
    struct ResultBuffer {
        length: u32,
        uuid: [u8; 16],
    }
    let mut result = ResultBuffer {
        length: 0,
        uuid: [0; 16],
    };
    let size = std::mem::size_of_val(&result);
    // SAFETY: the descriptor remains open and both C-layout buffers are live
    // for the call. No pathname is resolved again after opening the directory.
    let rc = unsafe {
        libc::fgetattrlist(
            directory.as_raw_fd(),
            (&raw mut attrs).cast(),
            (&raw mut result).cast(),
            size,
            0,
        )
    };
    if rc != 0 {
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::Unsupported {
            return Ok(None);
        }
        return Err(error);
    }
    let uuid = u128::from_be_bytes(result.uuid);
    Ok((result.length as usize == size && uuid != 0).then_some(uuid))
}

pub(crate) fn persistent_key(volume: u128, inode: u64) -> String {
    format!("macos:{volume:032x}:{inode}")
}

pub(super) fn verified_key(
    directory: &File,
    device: libc::dev_t,
    inode: u64,
    action: &Action<'_>,
) -> io::Result<String> {
    let legacy = format!("{device}:{inode}");
    let key = volume_uuid(directory)?
        .map_or_else(|| legacy.clone(), |volume| persistent_key(volume, inode));
    // Old cache receipts and pre-registration deletion manifests still require
    // an exact match. Only the Catalog upgrade can reconcile a renumbered device.
    if !matches!(action, Action::Verify(expected) | Action::Remove(Some(expected)) if *expected == legacy)
    {
        verify(&key, action)?;
    }
    Ok(key)
}
