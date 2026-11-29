//! What differs between operating systems in the library, besides the video decoder (`video::hw`). The only
//! place, with `video::hw`, that checks which system it is built for.

/// Makes a file readable by this user only, where the system has such permissions (Unix).
pub(crate) fn restrict_to_user(path: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = path;
}
