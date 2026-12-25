//! One display: `[[display]]`.

use crate::record::table;

table! {
    /// What differs for one display. It is meant by what is said here of its maker, model, serial number and connector.
    pub struct Display {
        /// Its maker, as its EDID says.
        pub make: Option<String> = None => Displays / Shown: "Maker",
        /// Its model.
        pub model: Option<String> = None => Displays / Shown: "Model",
        /// Its serial number.
        pub serial: Option<String> = None => Displays / Shown: "Serial Number",
        /// The connector it hangs on, for two that are alike in all of that.
        pub connector: Option<String> = None => Displays / Shown: "Connector",
        /// Whether it is an OLED, which wears out where a picture stands still. Without an answer it is none.
        pub oled: Option<bool> = None => Displays / Shown: "OLED" { words: "burn-in screensaver" },
    }
}

impl Display {
    /// Whether it is the one with this maker, model, serial number and connector. One that names nothing is none.
    pub fn is(&self, [make, model, serial, connector]: [&str; 4]) -> bool {
        let said = [(&self.make, make), (&self.model, model), (&self.serial, serial), (&self.connector, connector)];
        said.iter().any(|(said, _)| said.is_some())
            && said.iter().all(|(said, is)| said.as_deref().is_none_or(|said| said == *is))
    }
}
