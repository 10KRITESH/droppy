// Register just the visible surface. The compositor handles outside clicks
// without a transparent, screen-sized layer or a global mouse listener.
#[allow(clippy::single_component_path_imports)]
// generated bindings reference super::wayland_client
use wayland_client;
use wayland_client::protocol::wl_surface;
pub mod __interfaces {
    use wayland_client::protocol::__interfaces::*;
    wayland_scanner::generate_interfaces!("focus.xml");
}
use self::__interfaces::*;
wayland_scanner::generate_client_code!("focus.xml");
