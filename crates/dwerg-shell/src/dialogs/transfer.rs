//! The offer precedes the transfer. Progress and the saved file have their own notification.

use dwerg_services::{
    agents::{About, Question},
    obex,
};

use crate::dialog;

pub fn prepare(question: &mut Question) {
    if let Some(About::File { device, file, size, more, .. }) = &question.about {
        let device = dialog::clean(device, 32);
        question.title = match more {
            0 => format!("Receive a File from “{device}”?"),
            more => format!("Receive {} Files from “{device}”?", more + 1),
        };
        // Its end says what kind of file it is.
        let mut file = dialog::clean(file, 40);
        if *more > 0 {
            file = format!("{file} and {more} more");
        }
        question.message = match size {
            Some(size) => format!("{file}  ·  {}", obex::bytes(*size)),
            None => file,
        };
        if let Some(check) = question.checks.first_mut() {
            check.label = "Accept all files in this transfer".into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(device: &str, file: &str, more: usize) -> [String; 2] {
        let (device, file) = (device.to_owned(), file.to_owned());
        let about = Some(About::File { device, file, size: Some(4_600_000), more, code: None });
        let mut question = Question { about, ..Question::default() };
        prepare(&mut question);
        [question.title, question.message]
    }

    #[test]
    fn a_name_of_another_device_stays_in_its_line_however_it_is_written() {
        let plain = asked("Phone", "Coastline.jpg", 0);
        assert_eq!(plain, ["Receive a File from “Phone”?", "Coastline.jpg  ·  4.6 MB"]);
        assert_eq!(
            asked("Ph\non\u{7}e\u{202e}", "Coast\r\nline\u{1b}.jpg", 0),
            ["Receive a File from “Ph one”?", "Coast line.jpg  ·  4.6 MB"]
        );
        let long = format!("{}.jpg", "x".repeat(10_000));
        let [title, message] = asked(&long, &long, 19);
        assert!(title.starts_with("Receive 20 Files from “xxx") && title.chars().count() < 70, "{title}");
        assert!(message.ends_with("xxx.jpg and 19 more  ·  4.6 MB") && message.chars().count() < 75, "{message}");
    }
}
