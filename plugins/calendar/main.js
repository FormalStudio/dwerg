const DAY = 86400;
// As many as the desktop takes.
const MOST = 200;

function view() {
    return { agenda: true };
}

function reminders({ now, events, settings }) {
    if (!settings.reminders) return [];
    const lead = settings.lead === "never" ? null : Number(settings.lead) * 60;
    const all = events.flatMap((event, index) => {
        // A day has no start that a lead time could count from.
        const own = event.alarms.length > 0 || event.allDay || lead === null;
        const times = own ? event.alarms : [event.starts - lead];
        return times.map((at) => ({ event: index, at }));
    });
    return all
        .filter(({ at }) => at > now - DAY)
        .sort((one, other) => one.at - other.at)
        .slice(0, MOST);
}
