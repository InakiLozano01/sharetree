#![cfg_attr(not(unix), allow(dead_code))]

pub mod cli;

mod add;
mod advise;
mod attrs;
mod backend;
mod config;
mod devdrive;
mod git;
mod hash;
mod index;
mod interrupt;
mod pending;
mod reshare;
mod rm;
mod setup;
mod space;
mod util;
mod volume;
mod winclone;

#[cfg(all(unix, any(target_os = "macos", test)))]
mod dirclone;
#[cfg(unix)]
mod include;
#[cfg(any(unix, windows))]
mod reflink;
#[cfg(unix)]
mod warm;

#[cfg(target_os = "linux")]
mod linux;
mod overlay;
#[cfg(target_os = "macos")]
mod swap;
