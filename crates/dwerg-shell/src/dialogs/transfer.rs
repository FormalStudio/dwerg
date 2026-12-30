//! The offer precedes the transfer. Progress and the saved file have their own notification.

use dwerg_services::{
    agents::{About, Question},
    obex,
};

use crate::dialog;

pub fn prepare(question: &mut Question) {
    if let Some(About::File { device, file, size }) = &question.about {
        question.title = format!("Receive a File from “{device}”?");
        let file = dialog::clean(file, 100);
        question.message = match size {
            Some(size) => format!("{file}  ·  {}", obex::bytes(*size)),
            None => file,
        };
        if let Some(check) = question.checks.first_mut() {
            check.label = "Accept all files in this transfer".into();
        }
    }
}
