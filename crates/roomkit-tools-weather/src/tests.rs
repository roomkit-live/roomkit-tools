use super::*;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};

fn meteo(location: &str) -> WeatherResult {
    open_meteo::parse(location.to_owned(), &json!({
        "current": {"time":"2026-12-31T22:15", "temperature_2m":-3, "weather_code":71, "is_day":0},
        "hourly":{
            "time":["2026-12-31T22:00", "2026-12-31T23:00", "2027-01-01T00:00", "2027-01-01T01:00"],
            "temperature_2m":[-3, -4, -5, null], "weather_code":[71, 71, 0],
            "precipitation_probability":[60, 45, 5]
        },
        "daily":{
            "time":["2026-12-31","2027-01-01"],"temperature_2m_min":[-6,-7],
            "temperature_2m_max":[-2, 1],"weather_code":[71,1]
        }
    })).unwrap()
}

#[test]
fn meteo_handles_sparse_arrays_and_local_new_year() {
    let current = meteo("Montréal");
    assert_eq!(current.hourly.len(), 2);
    assert_eq!(current.condition, "snow");
    assert_eq!(current.is_day, Some(false));
    let tomorrow = select_day(current, 1).unwrap();
    assert_eq!(tomorrow.data.target_date, "2027-01-01");
    assert_eq!(tomorrow.data.hourly.len(), 1);
    assert_eq!(tomorrow.data.hourly[0].condition, "clear");
    let text: Value = serde_json::from_str(&tomorrow.text).unwrap();
    assert_eq!(
        text["hourly_time_c_condition_precipitation_percent"][0],
        json!(["00:00", -5.0, "clear", 5.0])
    );
    assert!(open_meteo::parse("Oslo".into(), &Value::Null).is_err());
}

#[test]
fn openweathermap_uses_local_dates_metric_units_and_three_hour_samples() {
    let now = json!({
        "dt": 0, "timezone": -18000, "main":{"temp":-1,"feels_like":-3},
        "wind":{"speed":5},"weather":[{"id":800,"icon":"01n"}]
    });
    let forecast = json!({"list":[
        {"dt":10800, "main":{"temp":-2}, "weather":[{"id":600}]},
        {"dt":21600, "main":{"temp":-4}, "weather":[{"id":601}], "pop":0.73, "snow":{"3h":1}},
        {"dt":64800, "main":{"temp":3}, "weather":[{"id":500}], "rain":{"3h":2}}
    ]});
    let data = openweathermap::parse("Toronto".into(), &now, &forecast).unwrap();
    assert_eq!(data.observed_at, "1969-12-31T19:00");
    assert_eq!(data.wind_kph, Some(18.0));
    assert_eq!(data.is_day, Some(false));
    assert_eq!(data.daily.len(), 2);
    let tomorrow = select_day(data, 1).unwrap().data;
    assert_eq!(tomorrow.hourly.len(), 2);
    assert_eq!(tomorrow.hourly[0].precipitation_probability, Some(73.0));
    assert_eq!(tomorrow.daily[1].precipitation_mm, Some(3.0));
    assert_eq!(tomorrow.daily[1].condition, "rain");
    let only_now = openweathermap::parse("Toronto".into(), &now, &Value::Null).unwrap();
    assert!(only_now.daily.is_empty());
    assert!(select_day(only_now, 1).is_err());
    assert!(openweathermap::parse("x".into(), &json!({"dt":1}), &forecast).is_err());
}

#[derive(Debug, Default)]
struct Fixture(AtomicUsize);

impl WeatherBackend for Fixture {
    fn name(&self) -> &'static str {
        "test"
    }

    fn read<'a>(
        &'a self,
        location: &'a str,
        _: &'a str,
        _: &'a CancellationToken,
    ) -> WeatherFuture<'a> {
        Box::pin(async move {
            self.0.fetch_add(1, Ordering::Relaxed);
            tokio::task::yield_now().await;
            Ok(meteo(location))
        })
    }
}

#[tokio::test]
async fn concurrent_calls_share_the_observation_across_days_but_not_languages() {
    let backend = Arc::new(Fixture::default());
    let tool = WeatherTool::new(Arc::<Fixture>::clone(&backend))
        .with_default_location("Montréal")
        .unwrap();
    let cancel = CancellationToken::new();
    let next = GetWeatherInput {
        location: Some(" MONTRÉAL ".into()),
        day_offset: Some(1),
        ..GetWeatherInput::default()
    };
    let (today, tomorrow) = tokio::join!(
        tool.get_weather(GetWeatherInput::default(), &cancel),
        tool.get_weather(next, &cancel)
    );
    assert_eq!(today.unwrap().data.hourly[0].time, "2026-12-31T23:00");
    assert_eq!(tomorrow.unwrap().data.hourly[0].time, "2027-01-01T00:00");
    assert_eq!(backend.0.load(Ordering::Relaxed), 1);
    let fr = GetWeatherInput {
        language: Some("fr".into()),
        ..GetWeatherInput::default()
    };
    tool.get_weather(fr, &cancel).await.unwrap();
    cancel.cancel();
    assert!(matches!(
        tool.get_weather(GetWeatherInput::default(), &cancel).await,
        Err(ToolError::Cancelled)
    ));
    assert_eq!(backend.0.load(Ordering::Relaxed), 2);
}

#[test]
fn credentials_are_host_only_and_redacted() {
    let backend = OpenWeatherMap::new("secret-value".into()).unwrap();
    assert!(!format!("{backend:?}").contains("secret-value"));
    assert!(OpenWeatherMap::new(" ".into()).is_err());
    assert!(
        serde_json::from_value::<GetWeatherInput>(json!({"backend":"openweathermap"})).is_err()
    );
}
