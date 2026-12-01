//! Where the title's raw interface meets typed Rust.
//!
//! The title calls us through tables of function pointers and passes plain
//! structures by pointer. Three small modules hold all of that:
//! [`object`] (what every object starts with, and its table), [`layout`]
//! (every structure the title passes or reads, with its size) and [`read`]
//! (taking a value out of a pointer the title passed). [`iid`] lists the
//! interface ids objects answer to. The rest of the crate sees typed values.

pub mod iid;
pub mod layout;
pub mod object;
pub mod read;

pub use object::{Header, Hresult, Kind, This};
