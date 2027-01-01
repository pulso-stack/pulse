//! The weather beside the clock, from Open-Meteo (<https://open-meteo.com>).
//!
//! Off by default. Requests are made in two cases only: the user searches for a city in the
//! window, and, while the weather is on and has a city, every 30 minutes for its weather. A
//! request holds the text of the search, or the coordinates of the city rounded to about one
//! kilometre, and no identifier. The phone asks nothing: it gets the result from this PC.
//!
//! [`http`] is the only file of this crate that uses the network, and it knows two hosts.

#![forbid(unsafe_code)]

mod http;
mod open_meteo;
mod service;

pub use http::Problem;
pub use open_meteo::{OpenMeteo, Report, Source};
pub use service::{Search, WeatherService};
