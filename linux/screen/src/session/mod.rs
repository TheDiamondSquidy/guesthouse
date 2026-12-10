//! Backend-agnostic guest screen session: input forwarding, capture state, frame routing,
//! window-size negotiation, clipboard/files workers, performance overlay sampler, and thumbnails.

pub mod capture_state;
pub mod clipboard_worker;
pub mod files_worker;
mod picture;
pub mod window_size;
