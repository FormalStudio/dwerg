pub(crate) struct Words {
    pub title: &'static str,
    pub scope: &'static str,
    pub files: &'static str,
    pub hash: &'static str,
    pub mode: &'static str,
    pub owner: &'static str,
    pub link: &'static str,
    pub byte: &'static str,
    pub bytes: &'static str,
    pub file: &'static str,
    pub file_plural: &'static str,
    pub non_text: &'static str,
    pub cancel: &'static str,
    pub install: &'static str,
}

const EN: Words = Words {
    title: "Review root privileges",
    scope: "These files can change what runs as root or give programs root privileges.",
    files: "Files with root privileges",
    hash: "Package hash",
    mode: "Mode",
    owner: "Owner",
    link: "Links to",
    byte: "byte",
    bytes: "bytes",
    file: "file",
    file_plural: "files",
    non_text: "This file isn’t text. Store can’t show its contents here, but the build can still use it.",
    cancel: "Cancel",
    install: "Install",
};

const ES: Words = Words {
    title: "Revisar privilegios de root",
    scope: "Estos archivos pueden cambiar lo que se ejecuta como root o dar privilegios de root a otros programas.",
    files: "Archivos con privilegios de root",
    hash: "Hash del paquete",
    mode: "Modo",
    owner: "Propietario",
    link: "Enlace a",
    file: "archivo",
    file_plural: "archivos",
    non_text: "Este archivo no es de texto. La tienda no puede mostrar su contenido, pero la compilación puede usarlo.",
    cancel: "Cancelar",
    install: "Instalar",
    ..EN
};

const NL: Words = Words {
    title: "Rootrechten controleren",
    scope: "Deze bestanden kunnen wijzigen wat als root wordt uitgevoerd of programma’s rootrechten geven.",
    files: "Bestanden met rootrechten",
    hash: "Pakkethash",
    mode: "Modus",
    owner: "Eigenaar",
    link: "Verwijst naar",
    file: "bestand",
    file_plural: "bestanden",
    non_text: "Dit is geen tekstbestand. De winkel kan de inhoud hier niet tonen. Het bouwproces kan het bestand wel gebruiken.",
    cancel: "Annuleren",
    install: "Installeren",
    ..EN
};

impl Words {
    pub fn size(&self, size: u64) -> String {
        let unit = if size == 1 { self.byte } else { self.bytes };
        format!("{size} {unit}")
    }

    pub fn count(&self, count: u64) -> String {
        let unit = if count == 1 { self.file } else { self.file_plural };
        format!("{count} {unit}")
    }
}

fn language(locale: &str) -> &'static Words {
    match locale.split(['_', '-', '.', '@']).next() {
        Some("es") => &ES,
        Some("nl") => &NL,
        _ => &EN,
    }
}

pub(crate) fn current() -> &'static Words {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .find_map(|key| std::env::var(key).ok().filter(|value| !value.is_empty()))
        .map_or(&EN, |locale| language(&locale))
}

#[test]
fn message_locales() {
    assert_eq!(language("es_ES.UTF-8").cancel, "Cancelar");
    assert_eq!(language("nl-BE").install, "Installeren");
    assert_eq!(language("C").install, "Install");
}
