//! Makes the copy of a server run on Virtax, and finds out whether it still is the server that was copied.
//!
//! One program does this in four places. On the old server it looks at what is there. In a helper machine on Virtax it
//! prepares: it makes all that takes long, with a copy of the disk that is thrown away. In the machine that a copy is
//! to run in it is the first program: it waits for the disk, makes the changes on it, and lets the copy start. In that
//! copy, once it runs, it looks again and says over the serial port what it sees, so that even a copy without a network
//! can tell what is wrong with it. It never changes the old server or the receiver's disk.

pub mod chain;
pub mod compare;
pub mod cpio;
pub mod facts;
pub mod said;
pub mod settings;
