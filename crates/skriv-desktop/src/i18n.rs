//! Minimal runtime localization: English is the default, German is selected from
//! `SKRIV_LANG`, the process locale variables, or macOS `AppleLanguages`.

use std::fmt::Display;
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    En,
    De,
}

static LANG: OnceLock<Lang> = OnceLock::new();

/// Cache the detected language once at startup.
pub fn init() {
    let _ = lang();
}

pub fn lang() -> Lang {
    *LANG.get_or_init(detect)
}

fn detect() -> Lang {
    if let Ok(v) = std::env::var("SKRIV_LANG") {
        if let Some(l) = tag_lang(&v) {
            return l;
        }
    }
    for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(v) = std::env::var(key) {
            if let Some(l) = tag_lang(&v) {
                return l;
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(out) = std::process::Command::new("defaults")
            .args(["read", "-g", "AppleLanguages"])
            .output()
        {
            if out.status.success() {
                if let Some(l) = apple_languages_lang(&String::from_utf8_lossy(&out.stdout)) {
                    return l;
                }
            }
        }
    }
    Lang::En
}

fn tag_lang(tag: &str) -> Option<Lang> {
    let t = tag.trim().to_ascii_lowercase();
    let code = t
        .split(|c: char| matches!(c, '_' | '-' | '.' | '@' | ' ' | '\t'))
        .next()
        .unwrap_or("");
    match code {
        "" | "c" | "posix" => None,
        "de" => Some(Lang::De),
        _ => Some(Lang::En),
    }
}

fn apple_languages_lang(raw: &str) -> Option<Lang> {
    for token in
        raw.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | ',' | '"' | '\'' | ';'))
    {
        if token.is_empty() {
            continue;
        }
        if let Some(l) = tag_lang(token) {
            return Some(l);
        }
    }
    None
}

/// Translate a static English UI string into the active language.
pub fn tr_text(en: &'static str) -> &'static str {
    match lang() {
        Lang::En => en,
        Lang::De => de(en),
    }
}

/// Translate a template containing `{}` placeholders and fill the arguments in order.
pub fn tr_fmt(en: &'static str, args: &[&dyn Display]) -> String {
    let mut out = tr_text(en).to_string();
    let mut from = 0;
    for arg in args {
        let Some(rel) = out[from..].find("{}") else {
            break;
        };
        let pos = from + rel;
        let value = arg.to_string();
        out.replace_range(pos..pos + 2, &value);
        from = pos + value.len();
    }
    out
}

fn de(en: &'static str) -> &'static str {
    match en {
        // Placeholders and common notices
        "Find in conversation…" => "Im Gespräch suchen…",
        "Search conversations, messages, or commands…" => {
            "Gespräche, Nachrichten oder Befehle durchsuchen…"
        }
        "Message…" => "Nachricht…",
        "Write your message…" => "Nachricht schreiben…",
        "Device name" => "Gerätename",
        "Type a name or phone number…" => "Name oder Telefonnummer eingeben…",
        "Zoom · {}%" => "Zoom · {}%",
        "Resyncing with phone…" => "Synchronisiere mit Telefon…",
        "Could not open file: {}" => "Datei konnte nicht geöffnet werden: {}",
        "Attach image or media for MMS" => "Bild oder Medium für MMS anhängen",
        "Phone is offline — connect to download this file" => {
            "Telefon ist offline – zum Herunterladen verbinden"
        }
        "Failed to download attachment: {}" => "Anhang konnte nicht heruntergeladen werden: {}",
        "Could not copy image" => "Bild konnte nicht kopiert werden",
        "Paste a skriv-pair:… ticket from your Kompakt first." => {
            "Zuerst ein skriv-pair:…-Ticket vom Kompakt einfügen."
        }
        "Connecting to Mudita Kompakt over Iroh…" => "Verbinde mit Mudita Kompakt über Iroh…",
        "Paired with {}" => "Mit {} gekoppelt",
        "Pairing failed: {}" => "Kopplung fehlgeschlagen: {}",
        "Pairing task error: {}" => "Kopplungsfehler: {}",
        "Add at least one recipient first" => "Zuerst mindestens einen Empfänger hinzufügen",

        // Sidebar and conversation list
        "Unread" => "Ungelesen",
        "Unread ({})" => "Ungelesen ({})",
        "Choose recipients…" => "Empfänger wählen…",
        "To: {}" => "An: {}",
        "New message" => "Neue Nachricht",
        "Discard (Esc)" => "Verwerfen (Esc)",
        "No conversations" => "Keine Gespräche",
        "All" => "Alle",
        "Archived" => "Archiviert",
        "New message ({})" => "Neue Nachricht ({})",
        "Draft: {}" => "Entwurf: {}",
        "Draft: Photo" => "Entwurf: Foto",
        "Mark read" => "Als gelesen markieren",
        "Mark unread" => "Als ungelesen markieren",
        "Unpin" => "Anheften aufheben",
        "Pin" => "Anheften",
        "Unmute" => "Stummschaltung aufheben",
        "Mute" => "Stumm schalten",
        "Unarchive" => "Aus Archiv nehmen",
        "Archive" => "Archivieren",
        "Confirm delete" => "Löschen bestätigen",
        "Delete" => "Löschen",

        // Onboarding and pairing
        "Pair your Mudita Kompakt" => "Mudita Kompakt koppeln",
        "Pair your Mudita Kompakt in Settings" => "Mudita Kompakt in den Einstellungen koppeln",
        "Open Skriv → Settings → Desktop Sync → Scan desktop QR on your Kompakt." => {
            "Skriv öffnen → Einstellungen → Desktop-Sync → Desktop-QR auf dem Kompakt scannen."
        }
        "Click to enlarge QR" => "Zum Vergrößern klicken",
        "Generating QR…" => "QR-Code wird erzeugt…",
        "Refresh QR code" => "QR-Code aktualisieren",
        "OR PASTE PHONE TICKET" => "ODER TELEFON-TICKET EINFÜGEN",
        "Pairing…" => "Koppeln…",
        "Pair" => "Koppeln",
        "Preview sample inbox" => "Beispiel-Posteingang anzeigen",
        "Select a conversation" => "Gespräch auswählen",
        "{} chars · {} SMS" => "{} Zeichen · {} SMS",
        "{} people" => "{} Personen",

        // Thread header, info popover, search and actions
        "Copied" => "Kopiert",
        "Copy all" => "Alle kopieren",
        "Copy number" => "Nummer kopieren",
        "Find in conversation ({})" => "Im Gespräch suchen ({})",
        "Conversation options" => "Gesprächsoptionen",
        "Older match ({} / Enter / ↑)" => "Älterer Treffer ({} / Enter / ↑)",
        "Newer match ({} / Shift+Enter / ↓)" => "Neuerer Treffer ({} / Shift+Enter / ↓)",
        "Close (Esc)" => "Schließen (Esc)",
        "Close" => "Schließen",
        "Back (Esc)" => "Zurück (Esc)",
        "↓ Jump to latest" => "↓ Zu neuesten springen",
        "Remove photo" => "Foto entfernen",
        "Attach photo or file ({})" => "Foto oder Datei anhängen ({})",
        "Send message (Enter)" => "Nachricht senden (Enter)",

        // Message bubbles, outbox and actions
        "Attachment" => "Anhang",
        "{} · Failed" => "{} · Fehlgeschlagen",
        "Retry" => "Erneut versuchen",
        "Dismiss" => "Ausblenden",
        "{} · Sending…" => "{} · Wird gesendet…",
        "Queued · will send when connected" => {
            "In Warteschlange · wird gesendet, sobald verbunden"
        }
        "Cancel" => "Abbrechen",
        " · Sending…" => " · Wird gesendet…",
        " · Failed" => " · Fehlgeschlagen",
        "Loading photo…" => "Foto wird geladen…",
        "Open {} · Right-click to show in folder" => {
            "{} öffnen · Rechtsklick zum Anzeigen im Ordner"
        }
        "Download and open {}" => "{} herunterladen und öffnen",
        "Downloading {}…" => "{} wird heruntergeladen…",
        "Message actions" => "Nachrichtenaktionen",
        "Copy image" => "Bild kopieren",
        "Copy text" => "Text kopieren",
        "You" => "Du",
        "Someone" => "Jemand",
        "{} {} · Click to also react" => "{} {} · Klicken, um ebenfalls zu reagieren",

        // New message pane
        "· Group MMS ({})" => "· Gruppen-MMS ({})",
        "Cancel (Esc)" => "Abbrechen (Esc)",
        "To:" => "An:",
        "You already have a conversation with {}" => "Es gibt bereits ein Gespräch mit {}",
        "Open conversation →" => "Gespräch öffnen →",
        "Contacts" => "Kontakte",
        "Matching contacts" => "Passende Kontakte",
        "Type a phone number above and press Enter." => {
            "Oben eine Telefonnummer eingeben und Enter drücken."
        }
        "No matching contacts — press Enter to message this number directly." => {
            "Keine passenden Kontakte – Enter drücken, um direkt an diese Nummer zu schreiben."
        }
        "Added" => "Hinzugefügt",
        "Sending to {}" => "Senden an {}",
        "+ Add recipient" => "+ Empfänger hinzufügen",

        // Quick switcher and shortcuts
        "No matches" => "Keine Treffer",
        "↑/↓ select · Enter open · Esc close" => {
            "↑/↓ auswählen · Enter öffnen · Esc schließen"
        }
        "Keyboard Shortcuts" => "Tastenkürzel",
        "Keyboard shortcuts" => "Tastenkürzel",
        "Global search & jump (chats, messages, commands)" => {
            "Globale Suche & Sprung (Chats, Nachrichten, Befehle)"
        }
        "Find inside current conversation" => "Im aktuellen Gespräch suchen",
        "Next / previous match in conversation" => "Nächster / vorheriger Treffer im Gespräch",
        "New message / Group MMS" => "Neue Nachricht / Gruppen-MMS",
        "Resync messages with phone" => "Nachrichten mit Telefon neu synchronisieren",
        "Zoom in / out / reset (80%–150%)" => "Hinein-/Herauszoomen / Zurücksetzen (80 %–150 %)",
        "Navigate controls (↑/↓/Home/End in chat list)" => {
            "Bedienelemente navigieren (↑/↓/Pos1/Ende in der Chatliste)"
        }
        "Previous / next conversation" => "Vorheriges / nächstes Gespräch",
        "Cycle System / Light / Dark mode" => "System / Hell / Dunkel durchschalten",
        "Paste clipboard image or file into composer" => {
            "Zwischenablage-Bild oder -Datei in den Editor einfügen"
        }
        "Attach photo or media file" => "Foto oder Mediendatei anhängen",
        "Send message / insert newline" => "Nachricht senden / Zeilenumbruch einfügen",
        "Scroll conversation history" => "Gesprächsverlauf scrollen",
        "Go back or close bar, compose view, dialog, or lightbox" => {
            "Zurück oder Leiste, Verfassen-Ansicht, Dialog oder Lightbox schließen"
        }

        // Sync status and title bar update pill
        "Not paired" => "Nicht gekoppelt",
        "Unpaired" => "Nicht gekoppelt",
        "Connecting…" => "Verbinde…",
        "Connecting · Local…" => "Verbinde · Lokal…",
        "Connecting over direct local P2P (relays disabled) · Click for sync settings" => {
            "Verbinde über direktes lokales P2P (Relays deaktiviert) · Klicken für Sync-Einstellungen"
        }
        "Connecting to phone · Click for sync settings" => {
            "Verbinde mit Telefon · Klicken für Sync-Einstellungen"
        }
        "Local" => "Lokal",
        "Direct" => "Direkt",
        "Direct P2P{}{}" => "Direktes P2P{}{}",
        "Relayed (E2E){}{}" => "Weitergeleitet (E2E){}{}",
        "Offline" => "Offline",
        "Offline · Local only" => "Offline · Nur lokal",
        " · Local only" => " · Nur lokal",
        "{} · Relayed{}" => "{} · Weitergeleitet{}",
        " · {} queued" => " · {} in Warteschlange",
        "Offline ({}) · Click for sync settings" => {
            "Offline ({}) · Klicken für Sync-Einstellungen"
        }
        "Local / Direct P2P only{} · Relays disabled · Click for sync settings" => {
            "Nur lokales / direktes P2P{} · Relays deaktiviert · Klicken für Sync-Einstellungen"
        }
        "Direct peer-to-peer{} · Click for sync settings" => {
            "Direktes Peer-to-Peer{} · Klicken für Sync-Einstellungen"
        }
        "End-to-end encrypted via Iroh relay{} · Click for sync settings" => {
            "Ende-zu-Ende-verschlüsselt über Iroh-Relay{} · Klicken für Sync-Einstellungen"
        }
        "Update available" => "Update verfügbar",
        "Update" => "Aktualisieren",
        "Skriv v{} available — click to update" => {
            "Skriv v{} verfügbar – zum Aktualisieren klicken"
        }
        "Downloading {}%…" => "Herunterladen {}%…",
        "Downloading…" => "Wird heruntergeladen…",
        "Updating…" => "Wird aktualisiert…",
        "Downloading Skriv update…" => "Skriv-Update wird heruntergeladen…",
        "Installing…" => "Wird installiert…",
        "Installing" => "Installieren",
        "Verifying and installing Skriv update…" => {
            "Skriv-Update wird überprüft und installiert…"
        }
        "Restart to update" => "Zum Aktualisieren neu starten",
        "Restart" => "Neu starten",
        "Skriv v{} ready — click to restart" => "Skriv v{} bereit – zum Neustarten klicken",
        "Settings · {}" => "Einstellungen · {}",
        "Settings" => "Einstellungen",
        "Search conversations, messages & commands ({})" => {
            "Gespräche, Nachrichten & Befehle durchsuchen ({})"
        }
        "Search conversations & messages…" => "Gespräche & Nachrichten durchsuchen…",

        // Quick jump command entries
        "Compose a 1:1 SMS or Group MMS" => "1:1-SMS oder Gruppen-MMS verfassen",
        "Phone sync, Local / Direct mode, appearance & text size" => {
            "Telefonsync, Lokal-/Direktmodus, Darstellung & Textgröße"
        }
        "Resync messages" => "Nachrichten neu synchronisieren",
        "Refresh conversations & messages from phone" => {
            "Gespräche & Nachrichten vom Telefon aktualisieren"
        }
        "Dark theme" => "Dunkles Design",
        "Appearance · Switch to Dark mode" => "Darstellung · In den Dunkelmodus wechseln",
        "Light theme" => "Helles Design",
        "Appearance · Switch to Light mode" => "Darstellung · In den Hellmodus wechseln",
        "System theme" => "Systemdesign",
        "Appearance · Follow OS dark/light mode" => {
            "Darstellung · Betriebssystem-Dunkel/Hell übernehmen"
        }
        "View all keyboard shortcuts" => "Alle Tastenkürzel anzeigen",
        "Commands" => "Befehle",
        "Active" => "Aktiv",
        "Theme" => "Design",
        "Conversations" => "Gespräche",
        "Messages" => "Nachrichten",

        // Settings
        "GENERAL" => "ALLGEMEIN",
        "Appearance" => "Darstellung",
        "System" => "System",
        "Dark" => "Dunkel",
        "Light" => "Hell",
        "Text size" => "Textgröße",
        "Zoom out ({})" => "Verkleinern ({})",
        "Reset to 100% ({})" => "Auf 100 % zurücksetzen ({})",
        "Zoom in ({})" => "Vergrößern ({})",
        "Notifications" => "Benachrichtigungen",
        "Desktop alerts for incoming messages" => "Desktop-Hinweise für eingehende Nachrichten",
        "Download ↗" => "Herunterladen ↗",
        "Checking…" => "Prüfe…",
        "Check" => "Prüfen",
        "Updates" => "Updates",
        "Check for updates" => "Nach Updates suchen",
        "Daily GitHub check · no identifiers sent" => {
            "Täglich GitHub-Prüfung · keine Kennungen gesendet"
        }
        "Resync messages from phone ({})" => "Nachrichten vom Telefon neu synchronisieren ({})",
        "Unpair phone" => "Telefon entkoppeln",
        "Unpair" => "Entkoppeln",
        "Local / Direct only" => "Nur lokal / direkt",
        "Never use relays — direct P2P only" => "Nie Relays verwenden – nur direktes P2P",
        "Relay status" => "Relay-Status",
        "Open ↗" => "Öffnen ↗",
        "Scan in Skriv on Kompakt → Desktop Sync" => {
            "In Skriv auf dem Kompakt scannen → Desktop-Sync"
        }
        "View v{} release notes" => "Versionshinweise zu v{} anzeigen",
        "Click to copy desktop ID" => "Zum Kopieren der Desktop-ID klicken",

        // Floating update pill and toast
        "Skriv v{} available" => "Skriv v{} verfügbar",
        "Downloading update… {}%" => "Update wird heruntergeladen… {}%",
        "Downloading update…" => "Update wird heruntergeladen…",
        "Verifying & installing…" => "Wird überprüft & installiert…",
        "Skriv v{} ready" => "Skriv v{} bereit",
        "Notes ↗" => "Hinweise ↗",

        // Notifications and dates
        "Sent {} photos" => "{} Fotos gesendet",
        "Sent a photo" => "Foto gesendet",
        "Sent {}" => "{} gesendet",

        // Updater status summaries
        "v{} · Up to date" => "v{} · Aktuell",
        "v{} available" => "v{} verfügbar",
        "Downloading… {}% ({} / {} MB)" => "Herunterladen… {}% ({} / {} MB)",
        "Downloading… {} MB" => "Herunterladen… {} MB",
        "Verifying signature & installing…" => "Signatur wird überprüft & installiert…",
        "v{} ready — restart to finish" => "v{} bereit – zum Abschluss neu starten",
        "Install manually from GitHub" => "Manuell von GitHub installieren",
        "Signature verification failed" => "Signaturprüfung fehlgeschlagen",
        "No update manifest published yet" => "Noch kein Update-Manifest veröffentlicht",
        "Could not reach GitHub" => "GitHub nicht erreichbar",
        "SYNC" => "SYNC",
        "Sent an attachment" => "Anhang gesendet",
        "Today" => "Heute",
        "Yesterday" => "Gestern",
        _ => en,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_tags() {
        assert_eq!(tag_lang("de_DE.UTF-8"), Some(Lang::De));
        assert_eq!(tag_lang("de-AT"), Some(Lang::De));
        assert_eq!(tag_lang("DE"), Some(Lang::De));
        assert_eq!(tag_lang("en_US.UTF-8"), Some(Lang::En));
        assert_eq!(tag_lang("C.UTF-8"), None);
        assert_eq!(tag_lang("POSIX"), None);
        assert_eq!(tag_lang(""), None);
    }

    #[test]
    fn apple_languages_output() {
        let de = "(\n    de,\n    en-US,\n    fr-FR\n)";
        assert_eq!(apple_languages_lang(de), Some(Lang::De));
        let en = "(\n    \"en-US\",\n    \"de-DE\"\n)";
        assert_eq!(apple_languages_lang(en), Some(Lang::En));
        assert_eq!(apple_languages_lang("()"), None);
    }

    #[test]
    fn placeholders_preserved() {
        let pairs = [
            ("Zoom · {}%", "Zoom · {}%"),
            ("{} people", "{} Personen"),
            (
                "{} {} · Click to also react",
                "{} {} · Klicken, um ebenfalls zu reagieren",
            ),
        ];
        for (en, de_text) in pairs {
            assert_eq!(de(en), de_text);
            assert_eq!(en.matches("{}").count(), de_text.matches("{}").count());
        }
    }
}
