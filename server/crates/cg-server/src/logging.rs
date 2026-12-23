//! Plain stdout server-event logging.

/// One server-event line on stdout — lobby lifecycle, joins/leaves, and
/// epoch events. Deliberately plain: `cg-server <unix> | <text>`.
pub fn log(text: &str) {
    println!("cg-server {} | {text}", crate::clock::unix_now());
}
