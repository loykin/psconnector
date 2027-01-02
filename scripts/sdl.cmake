# Used when SDL is built (see .cargo/config.toml). SDL has a copy of hidapi in it, and on macOS left these functions
# the names they have in the hidapi the app uses too: a program cannot have both.
foreach(name get_location_id get_open_exclusive is_device_open_exclusive set_open_exclusive)
    add_compile_definitions(hid_darwin_${name}=SDL_hid_darwin_${name})
endforeach()
