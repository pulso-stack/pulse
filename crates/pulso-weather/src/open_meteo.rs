//! What is asked of Open-Meteo and how its answers are read.

use pulso_core::weather::City;
use serde::Deserialize;

use crate::http::{self, Host, Problem};

/// Most cities a search gives.
const MAX_RESULTS: usize = 6;

/// The weather of a city, in whole degrees Celsius.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Report {
    /// Temperature now.
    pub temp: i16,
    /// Highest of the day.
    pub high: i16,
    /// Lowest of the day.
    pub low: i16,
    /// WMO weather code.
    pub code: u8,
    /// The sun is up.
    pub day: bool,
}

/// Where the weather comes from. The tests have one without a network.
pub trait Source: Send + Sync {
    /// The weather of `city` now.
    fn weather(&self, city: &City) -> Result<Report, Problem>;
    /// Cities whose name is like `text`.
    fn search(&self, text: &str) -> Result<Vec<City>, Problem>;
}

/// The real one.
#[derive(Debug, Clone, Copy, Default)]
pub struct OpenMeteo;

impl Source for OpenMeteo {
    fn weather(&self, city: &City) -> Result<Report, Problem> {
        read_weather(&http::get(Host::Forecast, &weather_query(city))?)
    }

    fn search(&self, text: &str) -> Result<Vec<City>, Problem> {
        read_cities(&http::get(Host::Search, &search_query(text))?)
    }
}

fn weather_query(city: &City) -> String {
    let degrees = |hundredths: i16| f64::from(hundredths) / 100.0;
    format!(
        "/v1/forecast?latitude={:.2}&longitude={:.2}&current=temperature_2m,weather_code,is_day\
         &daily=temperature_2m_max,temperature_2m_min&timezone=auto&forecast_days=1",
        degrees(city.latitude),
        degrees(city.longitude),
    )
}

fn search_query(text: &str) -> String {
    let name = http::escape(text.trim());
    format!("/v1/search?name={name}&count={MAX_RESULTS}&language=en&format=json")
}

#[derive(Deserialize)]
struct Forecast {
    current: Current,
    daily: Daily,
}

#[derive(Deserialize)]
struct Current {
    temperature_2m: f64,
    weather_code: u8,
    is_day: u8,
}

#[derive(Deserialize)]
struct Daily {
    temperature_2m_max: Vec<f64>,
    temperature_2m_min: Vec<f64>,
}

/// A temperature there can be on this planet, rounded.
fn whole(degrees: f64) -> Option<i16> {
    #[allow(clippy::cast_possible_truncation)] // checked: -100 to 70
    (-100.0..=70.0)
        .contains(&degrees)
        .then(|| degrees.round() as i16)
}

fn read_weather(text: &str) -> Result<Report, Problem> {
    let forecast: Forecast = serde_json::from_str(text).map_err(|_| Problem::Answer)?;
    let first = |list: &[f64]| list.first().copied().and_then(whole);
    let report = || {
        Some(Report {
            temp: whole(forecast.current.temperature_2m)?,
            high: first(&forecast.daily.temperature_2m_max)?,
            low: first(&forecast.daily.temperature_2m_min)?,
            code: Some(forecast.current.weather_code).filter(|code| *code <= 99)?,
            day: forecast.current.is_day != 0,
        })
    };
    report().ok_or(Problem::Answer)
}

#[derive(Deserialize)]
struct Found {
    /// Absent when no city has the name.
    #[serde(default)]
    results: Vec<Place>,
}

#[derive(Deserialize)]
struct Place {
    name: String,
    latitude: f64,
    longitude: f64,
    admin1: Option<String>,
    country: Option<String>,
}

fn read_cities(text: &str) -> Result<Vec<City>, Problem> {
    let found: Found = serde_json::from_str(text).map_err(|_| Problem::Answer)?;
    let city = |place: Place| {
        let region = [place.admin1, place.country].into_iter().flatten();
        let region = region.collect::<Vec<_>>().join(", ");
        City::new(&place.name, &region, place.latitude, place.longitude)
    };
    Ok(found
        .results
        .into_iter()
        .filter_map(city)
        .take(MAX_RESULTS)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANSWER: &str = r#"{"latitude":-25.4,"timezone":"America/Sao_Paulo",
        "current":{"time":"2027-01-01T20:00","interval":900,"temperature_2m":20.7,"weather_code":51,"is_day":0},
        "daily":{"time":["2027-01-01"],"temperature_2m_max":[25.4],"temperature_2m_min":[-0.4]}}"#;

    #[test]
    fn a_forecast_is_read_and_rounded() {
        let report = Report {
            temp: 21,
            high: 25,
            low: 0,
            code: 51,
            day: false,
        };
        assert_eq!(read_weather(ANSWER), Ok(report));
    }

    #[test]
    fn a_strange_forecast_is_refused() {
        for (from, to) in [
            ("20.7", "1e9"),
            ("20.7", "null"),
            ("51", "100"),
            ("51", "-1"),
            ("[25.4]", "[]"),
            ("\"daily\"", "\"weekly\""),
            ("{\"latitude\"", "[\"latitude\""),
        ] {
            let text = ANSWER.replacen(from, to, 1);
            assert_eq!(read_weather(&text), Err(Problem::Answer), "{to}");
        }
    }

    #[test]
    fn cities_are_read_and_those_without_a_place_are_left_out() {
        let text = r#"{"results":[
            {"id":1,"name":"Exampleville","latitude":-25.42778,"longitude":-49.27306,"country":"Country","admin1":"State"},
            {"id":2,"name":"Exampleville","latitude":91.0,"longitude":0.0},
            {"id":3,"name":"Elsewhere","latitude":1.0,"longitude":2.0}]}"#;
        let cities = read_cities(text).unwrap();
        assert_eq!(cities.len(), 2);
        assert_eq!(cities[0].region, "State, Country");
        assert_eq!(cities[1].region, "");
        // No city of that name: the answer has no list.
        assert_eq!(read_cities(r#"{"generationtime_ms":0.2}"#), Ok(Vec::new()));
        assert_eq!(read_cities("<html>"), Err(Problem::Answer));
    }

    #[test]
    fn a_request_holds_the_rounded_place_and_nothing_else() {
        let city = City::new("Exampleville", "State", -25.427_78, 0.004).unwrap();
        let query = weather_query(&city);
        assert!(query.starts_with("/v1/forecast?latitude=-25.43&longitude=0.00&current="));
        assert!(!query.contains("Exampleville") && !query.contains("State"));
        assert_eq!(
            search_query(" New York "),
            "/v1/search?name=New%20York&count=6&language=en&format=json"
        );
    }

    #[test]
    #[ignore = "asks the real server"]
    fn the_real_server_answers() {
        let cities = OpenMeteo.search("Berlin").unwrap();
        let report = OpenMeteo.weather(&cities[0]).unwrap();
        assert!(report.low <= report.high);
    }
}
