//! The `cvs` program as a program: its command line, and whole pserver sessions.
//!
//! The tests play the server themselves, so they need no account, no network, and no
//! external `cvs.exe`.

mod common;

mod add_remove;
mod checkout;
mod cli;
mod commit;
mod import;
mod queries;
mod release;
mod tag;
mod transport;
mod update;
mod watch;
