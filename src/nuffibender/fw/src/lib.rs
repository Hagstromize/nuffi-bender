#![no_std]
#![no_main]

pub use tiliqua_pac as pac;
pub use tiliqua_hal as hal;

hal::impl_tiliqua_soc_pac!();

tiliqua_lib::impl_handlers!(Serial0);
tiliqua_lib::impl_tick!(Clint);

pub mod bender;
pub mod options;
pub mod radial;
pub mod trig;
pub mod clock;
pub mod list;
pub mod spool;
pub mod visual;
