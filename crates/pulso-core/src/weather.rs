//! The weather beside the clock (off by default): the settings and what the page gets. The
//! requests are made by the crate `pulso-weather`; nothing here uses the network.

use serde::{Deserialize, Serialize};

/// A city the user picked from the results of a search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawCity")]
pub struct City {
    /// Name shown beside the temperature.
    pub name: String,
    /// State and country, to tell cities of the same name apart in the window.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub region: String,
    /// Hundredths of a degree north. About one kilometre: enough for the weather of a city.
    pub latitude: i16,
    /// Hundredths of a degree east.
    pub longitude: i16,
}

/// [`City`] before it is checked.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCity {
    name: String,
    #[serde(default)]
    region: String,
    latitude: i16,
    longitude: i16,
}

/// For `skip_serializing_if`.
fn is_false(value: &bool) -> bool {
    !value
}

/// Longest name of a city or of its region, in characters.
const MAX_NAME: usize = 60;

/// One line of plain text, cut to [`MAX_NAME`] characters.
fn line(text: &str) -> String {
    let plain = text.chars().filter(|c| !c.is_control()).take(MAX_NAME);
    plain.collect::<String>().trim().to_string()
}

impl City {
    /// A city, or `None` without a name or outside the globe. Degrees are rounded.
    pub fn new(name: &str, region: &str, latitude: f64, longitude: f64) -> Option<Self> {
        let hundredths = |degrees: f64, most: f64| {
            let inside = degrees.is_finite() && degrees.abs() <= most;
            #[allow(clippy::cast_possible_truncation)] // at most 18000
            inside.then(|| (degrees * 100.0).round() as i16)
        };
        let city = Self {
            name: line(name),
            region: line(region),
            latitude: hundredths(latitude, 90.0)?,
            longitude: hundredths(longitude, 180.0)?,
        };
        (!city.name.is_empty()).then_some(city)
    }
}

impl TryFrom<RawCity> for City {
    type Error = &'static str;

    fn try_from(raw: RawCity) -> Result<Self, Self::Error> {
        let (latitude, longitude) = (f64::from(raw.latitude), f64::from(raw.longitude));
        let city = Self::new(&raw.name, &raw.region, latitude / 100.0, longitude / 100.0);
        city.ok_or("the city has no name or is not on the globe")
    }
}

/// Where the weather is in a wide clock card.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WeatherSide {
    /// Beside the date.
    #[default]
    Date,
    /// At the right end of the card.
    Right,
}

impl WeatherSide {
    /// True for the side Pulso starts with.
    pub fn is_date(&self) -> bool {
        *self == Self::Date
    }

    /// Reads `date` or `right`.
    pub fn from_name(text: &str) -> Option<Self> {
        match text {
            "date" => Some(Self::Date),
            "right" => Some(Self::Right),
            _ => None,
        }
    }
}

/// The `weather` object of the settings file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct WeatherSettings {
    /// The user turned the weather on. Only then does Pulso ask for it.
    pub on: bool,
    /// The city. Without one nothing is asked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub city: Option<City>,
    /// Where the weather is in a wide clock card.
    #[serde(skip_serializing_if = "WeatherSide::is_date")]
    pub side: WeatherSide,
    /// The clock card keeps the look of its theme, without the photo of the sky.
    #[serde(skip_serializing_if = "is_false")]
    pub plain: bool,
}

impl WeatherSettings {
    /// True while the user never touched them.
    pub fn is_untouched(&self) -> bool {
        *self == Self::default()
    }

    /// The city to ask for, or `None` while nothing may be asked.
    pub fn wanted(&self) -> Option<&City> {
        self.city.as_ref().filter(|_| self.on)
    }
}

/// The weather as the page gets it. Temperatures are whole degrees Celsius.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Weather {
    /// Name of the city.
    pub place: String,
    /// Temperature now.
    pub temp: i16,
    /// Highest temperature of the day.
    pub high: i16,
    /// Lowest temperature of the day.
    pub low: i16,
    /// WMO weather code, 0 to 99.
    pub code: u8,
    /// The sun is up there.
    pub day: bool,
    /// Seconds since Pulso got it.
    #[serde(default)]
    pub age: u64,
    /// Where it is in a wide clock card; absent beside the date.
    #[serde(default, skip_serializing_if = "WeatherSide::is_date")]
    pub side: WeatherSide,
    /// No photo of the sky behind the clock; absent with the photo.
    #[serde(default, skip_serializing_if = "is_false")]
    pub plain: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_city_has_a_name_and_a_place_on_the_globe() {
        let city = City::new(
            " Example\u{7}ville ",
            "State, Country",
            -25.427_78,
            -49.273_06,
        );
        let city = city.unwrap();
        assert_eq!(city.name, "Exampleville");
        assert_eq!((city.latitude, city.longitude), (-2543, -4927));
        let text = serde_json::to_string(&city).unwrap();
        assert_eq!(serde_json::from_str::<City>(&text).unwrap(), city);
        assert_eq!(
            City::new(&"x".repeat(99), "", 0.0, 0.0).unwrap().name.len(),
            MAX_NAME
        );
        for (latitude, longitude) in [
            (90.1, 0.0),
            (0.0, -180.1),
            (f64::NAN, 0.0),
            (0.0, f64::INFINITY),
        ] {
            assert_eq!(City::new("x", "", latitude, longitude), None);
        }
        assert_eq!(City::new(" \n", "", 0.0, 0.0), None);
        for bad in [
            r#"{"name":"","latitude":0,"longitude":0}"#,
            r#"{"name":"x","latitude":9001,"longitude":0}"#,
            r#"{"name":"x","latitude":0,"longitude":0,"street":"y"}"#,
            r#"{"name":"x"}"#,
        ] {
            assert!(serde_json::from_str::<City>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn nothing_is_wanted_until_it_is_on_and_has_a_city() {
        let mut settings = WeatherSettings::default();
        assert!(settings.is_untouched() && settings.wanted().is_none());
        settings.city = City::new("Exampleville", "", 1.0, 2.0);
        assert!(settings.wanted().is_none());
        settings.on = true;
        assert_eq!(settings.wanted(), settings.city.as_ref());
        settings.city = None;
        assert!(settings.wanted().is_none());
    }

    #[test]
    fn the_photo_is_there_until_the_user_takes_it_away() {
        let settings = WeatherSettings::default();
        assert!(!settings.plain);
        assert_eq!(serde_json::to_string(&settings).unwrap(), r#"{"on":false}"#);
        let plain: WeatherSettings = serde_json::from_str(r#"{"plain":true}"#).unwrap();
        assert!(plain.plain && !plain.is_untouched());
    }

    #[test]
    fn sides_have_names() {
        for side in [WeatherSide::Date, WeatherSide::Right] {
            let name = serde_json::to_value(side).unwrap();
            assert_eq!(WeatherSide::from_name(name.as_str().unwrap()), Some(side));
        }
        assert_eq!(WeatherSide::from_name("left"), None);
    }
}
