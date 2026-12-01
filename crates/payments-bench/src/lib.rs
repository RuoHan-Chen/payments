//! Benchmark harnesses for the settlement strategies.
//!
//! `finite` measures how long a fixed trace takes to complete. `saturation` offers load on an
//! open-loop schedule and finds the highest rate a strategy sustains.

#![deny(unsafe_code)]

pub mod config;
pub mod environment;
pub mod finite;
pub mod output;
pub mod saturation;
pub mod watchdog;
