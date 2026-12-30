const HOURS = 3600;
// Territories that say temperatures in Fahrenheit.
const FAHRENHEIT = ["US", "BS", "BZ", "KY", "LR", "PW", "FM", "MH", "PR", "GU", "VI", "AS", "MP"];

function places(input) {
    const here = input.settings.here && input.location ? [{ name: "Current Location", ...input.location }] : [];
    const cities = input.settings.cities ? input.places : [];
    return [...here, ...cities].slice(0, 8);
}

function requests(input) {
    const all = places(input);
    if (all.length === 0) return [];
    const list = (key) => all.map((place) => place[key].toFixed(1)).join(",");
    return [
        `https://api.open-meteo.com/v1/forecast?latitude=${list("latitude")}&longitude=${list("longitude")}` +
            "&current=temperature_2m,weather_code,is_day" +
            "&daily=weather_code,temperature_2m_max,temperature_2m_min&timezone=auto&forecast_days=4",
    ];
}

// The codes of the WMO, as Open-Meteo gives them.
function sky(code, day) {
    const time = day ? "" : "-night";
    if (code === 0) return ["Clear", `weather-clear${time}-symbolic`];
    if (code <= 2) return ["Partly Cloudy", `weather-few-clouds${time}-symbolic`];
    if (code === 3) return ["Overcast", "weather-overcast-symbolic"];
    if (code <= 48) return ["Fog", "weather-fog-symbolic"];
    if (code <= 57) return ["Drizzle", "weather-showers-scattered-symbolic"];
    if (code <= 67) return ["Rain", "weather-showers-symbolic"];
    if (code <= 77) return ["Snow", "weather-snow-symbolic"];
    if (code <= 82) return ["Showers", "weather-showers-symbolic"];
    if (code <= 86) return ["Snow Showers", "weather-snow-symbolic"];
    return ["Thunderstorm", "weather-storm-symbolic"];
}

function isFahrenheit(input) {
    if (input.settings.units !== "auto") return input.settings.units === "fahrenheit";
    const territory = /^[a-z]+_([A-Z]{2})/.exec(input.locale.measurement);
    return territory !== null && FAHRENHEIT.includes(territory[1]);
}

function view(input) {
    const all = places(input);
    const answer = input.answers[0];
    if (!answer || input.now - answer.at > 6 * HOURS) return {};
    // One place comes as an object, several as a list.
    const forecasts = [answer.body].flat();
    if (forecasts.length !== all.length) return {};
    const fahrenheit = isFahrenheit(input);
    const degrees = (celsius) => `${Math.round(fahrenheit ? celsius * 1.8 + 32 : celsius) || 0}°`;

    const rows = [];
    all.forEach((place, index) => {
        const { current, daily, utc_offset_seconds: offset } = forecasts[index];
        const [name, icon] = sky(current.weather_code, current.is_day === 1);
        rows.push({ icon, title: place.name, detail: name, value: degrees(current.temperature_2m) });
        if (index > 0) return;
        const today = new Date((input.now + offset) * 1000).toISOString().slice(0, 10);
        daily.time.forEach((date, day) => {
            if (date <= today) return;
            const [weather, sign] = sky(daily.weather_code[day], true);
            const names = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
            rows.push({
                icon: sign,
                title: names[new Date(`${date}T12:00:00Z`).getUTCDay()],
                detail: weather,
                value: `${degrees(daily.temperature_2m_max[day])} / ${degrees(daily.temperature_2m_min[day])}`,
                minor: true,
            });
        });
    });
    const answered = { section: { title: "Weather", rows } };
    if (input.settings.bar) {
        const { icon, value, title, detail } = rows[0];
        answered.bar = { icon, text: value, label: `${title}, ${detail}, ${value}` };
    }
    return answered;
}
