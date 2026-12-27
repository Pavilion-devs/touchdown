//! Makes the copy of a server run on Virtax, and finds out whether it still is the server that was copied.
//!
//! One program does this in three places. On the old server it looks at what is there. In a helper machine on Virtax it
//! changes a copy of the disk, and never the server or the receiver's disk. In that copy, once it runs, it looks again
//! and says over the serial port what it sees, so that even a copy without a network can tell what is wrong with it.

pub mod compare;
pub mod facts;
pub mod said;
pub mod settings;
