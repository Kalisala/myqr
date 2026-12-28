//! Semantic barcode meaning interpreter.
//!
//! Turns raw barcode text + symbology format into a plain-English explanation,
//! structured fields, validation insights, and actionable quick actions.

use rxing::BarcodeFormat;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeaningCategory {
    WebsiteUrl,
    WifiNetwork,
    ContactCard,
    Email,
    PhoneNumber,
    SmsMessage,
    Location,
    CalendarEvent,
    TwoFactorAuth,
    BookIsbn,
    RetailProduct,
    StructuredJson,
    CryptoPayment,
    Identifier,
    PlainText,
}

impl MeaningCategory {
    pub fn label(self) -> &'static str {
        match self {
            Self::WebsiteUrl => "Website URL",
            Self::WifiNetwork => "Wi-Fi Network",
            Self::ContactCard => "Contact Card",
            Self::Email => "Email",
            Self::PhoneNumber => "Phone Number",
            Self::SmsMessage => "SMS Message",
            Self::Location => "Geographic Location",
            Self::CalendarEvent => "Calendar Event",
            Self::TwoFactorAuth => "2FA Authenticator",
            Self::BookIsbn => "Book (ISBN)",
            Self::RetailProduct => "Retail Product",
            Self::StructuredJson => "JSON Data",
            Self::CryptoPayment => "Payment URI",
            Self::Identifier => "Code / Identifier",
            Self::PlainText => "Plain Text",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeaningField {
    pub label: String,
    pub value: String,
    /// Sensitive fields (e.g., Wi-Fi password, 2FA secret) can be masked in the UI until revealed.
    pub secret: bool,
}

impl MeaningField {
    pub fn new(label: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
            secret: false,
        }
    }

    pub fn secret(label: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
            secret: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuickAction {
    OpenUrl { label: String, url: String },
    CopyText { label: String, text: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BarcodeMeaning {
    pub category: MeaningCategory,
    pub headline: String,
    pub fields: Vec<MeaningField>,
    pub format_note: String,
    pub notes: Vec<String>,
    pub actions: Vec<QuickAction>,
}

pub fn format_display_name(format: BarcodeFormat) -> &'static str {
    match format {
        BarcodeFormat::QR_CODE => "QR Code",
        BarcodeFormat::MICRO_QR_CODE => "Micro QR",
        BarcodeFormat::DATA_MATRIX => "Data Matrix",
        BarcodeFormat::AZTEC => "Aztec",
        BarcodeFormat::PDF_417 => "PDF417",
        BarcodeFormat::MAXICODE => "MaxiCode",
        BarcodeFormat::EAN_13 => "EAN-13",
        BarcodeFormat::EAN_8 => "EAN-8",
        BarcodeFormat::UPC_A => "UPC-A",
        BarcodeFormat::UPC_E => "UPC-E",
        BarcodeFormat::UPC_EAN_EXTENSION => "UPC/EAN Ext",
        BarcodeFormat::CODE_128 => "Code 128",
        BarcodeFormat::CODE_39 => "Code 39",
        BarcodeFormat::CODE_93 => "Code 93",
        BarcodeFormat::ITF => "ITF (2 of 5)",
        BarcodeFormat::CODABAR => "Codabar",
        BarcodeFormat::RSS_14 => "GS1 DataBar",
        BarcodeFormat::RSS_EXPANDED => "GS1 DataBar Exp",
        BarcodeFormat::TELEPEN => "Telepen",
        _ => "Barcode",
    }
}

pub fn format_explanation(format: BarcodeFormat) -> &'static str {
    match format {
        BarcodeFormat::QR_CODE => {
            "2D matrix code with built-in error correction, widely used for links, Wi-Fi, contacts, and apps."
        }
        BarcodeFormat::MICRO_QR_CODE => {
            "Compact 2D QR variant designed for very small labels and limited payloads."
        }
        BarcodeFormat::DATA_MATRIX => {
            "High-density 2D matrix commonly used on electronics, healthcare labels, and small parts."
        }
        BarcodeFormat::AZTEC => {
            "2D matrix with a central bullseye finder, widely used on boarding passes and train tickets."
        }
        BarcodeFormat::PDF_417 => {
            "Stacked 2D barcode used on ID cards, shipping manifests, and boarding passes."
        }
        BarcodeFormat::MAXICODE => {
            "Fixed-size 2D hexagonal code used primarily by shipping carriers (e.g., UPS)."
        }
        BarcodeFormat::EAN_13 => {
            "13-digit international retail barcode (GS1 prefix + item identifier + Mod-10 check digit)."
        }
        BarcodeFormat::EAN_8 => {
            "Compact 8-digit international retail barcode for small consumer packaging."
        }
        BarcodeFormat::UPC_A => {
            "12-digit North American retail product barcode (compatible with EAN-13 prefixed with 0)."
        }
        BarcodeFormat::UPC_E => {
            "Zero-suppressed 8-digit compact UPC barcode for small retail packages."
        }
        BarcodeFormat::CODE_128 => {
            "High-density 1D barcode encoding full ASCII; widely used in shipping, logistics, and GS1-128."
        }
        BarcodeFormat::CODE_39 => {
            "Alphanumeric 1D barcode common in industrial labels, asset tags, and inventory tracking."
        }
        BarcodeFormat::CODE_93 => {
            "Compact alphanumeric 1D barcode with dual check characters, used in logistics and postal labels."
        }
        BarcodeFormat::ITF => {
            "Interleaved 2 of 5 numeric-only 1D barcode, commonly printed on shipping cartons (ITF-14)."
        }
        BarcodeFormat::CODABAR => {
            "Numeric + symbol 1D barcode historically used in libraries, blood banks, and parcel tracking."
        }
        BarcodeFormat::RSS_14 | BarcodeFormat::RSS_EXPANDED => {
            "GS1 DataBar retail/fresh-food barcode carrying GTIN and optional batch/expiry attributes."
        }
        _ => "Machine-readable optical barcode payload.",
    }
}

/// Interpret what a decoded barcode means in plain English with structured details.
pub fn interpret_barcode(format: BarcodeFormat, raw: &str) -> BarcodeMeaning {
    let trimmed = raw.trim();
    let format_note = format_explanation(format).to_string();

    // 1. Structured 2D / URI formats (order matters: specific schemes first).
    if let Some(m) = parse_wifi(trimmed, &format_note) {
        return m;
    }
    if let Some(m) = parse_otpauth(trimmed, &format_note) {
        return m;
    }
    if let Some(m) = parse_vcard(trimmed, &format_note) {
        return m;
    }
    if let Some(m) = parse_mecard(trimmed, &format_note) {
        return m;
    }
    if let Some(m) = parse_calendar(trimmed, &format_note) {
        return m;
    }
    if let Some(m) = parse_email(trimmed, &format_note) {
        return m;
    }
    if let Some(m) = parse_sms(trimmed, &format_note) {
        return m;
    }
    if let Some(m) = parse_phone(trimmed, &format_note) {
        return m;
    }
    if let Some(m) = parse_geo(trimmed, &format_note) {
        return m;
    }
    if let Some(m) = parse_url(trimmed, &format_note) {
        return m;
    }
    if let Some(m) = parse_crypto_payment(trimmed, &format_note) {
        return m;
    }

    // 2. Retail / ISBN 1D barcodes (EAN-13, EAN-8, UPC-A, UPC-E).
    if matches!(
        format,
        BarcodeFormat::EAN_13 | BarcodeFormat::EAN_8 | BarcodeFormat::UPC_A | BarcodeFormat::UPC_E
    ) {
        return parse_retail_code(format, trimmed, &format_note);
    }

    // 3. Structured JSON payload.
    if let Some(m) = parse_json_summary(trimmed, &format_note) {
        return m;
    }

    // 4. Generic 1D identifier vs plain text.
    parse_generic(format, trimmed, &format_note)
}

fn parse_wifi(raw: &str, format_note: &str) -> Option<BarcodeMeaning> {
    let rest = strip_prefix_ci(raw, "WIFI:")?;
    let mut ssid = String::new();
    let mut auth = String::new();
    let mut password = String::new();
    let mut hidden: Option<bool> = None;

    for token in split_escaped(rest, ';') {
        if token.is_empty() {
            continue;
        }
        if let Some((k, v)) = token.split_once(':') {
            let val = unescape_wifi(v);
            match k.to_ascii_uppercase().as_str() {
                "S" => ssid = val,
                "T" => auth = val,
                "P" => password = val,
                "H" => hidden = Some(val.eq_ignore_ascii_case("true") || val == "1"),
                _ => {}
            }
        }
    }

    let auth_label = match auth.to_ascii_uppercase().as_str() {
        "" | "NOPASS" => "Open (No Password)".to_string(),
        "WPA" => "WPA / WPA2".to_string(),
        "WPA2" => "WPA2".to_string(),
        "WPA3" | "SAE" => "WPA3 (SAE)".to_string(),
        "WEP" => "WEP (Legacy)".to_string(),
        other => other.to_string(),
    };

    let display_ssid = if ssid.is_empty() { "(unnamed)" } else { &ssid };
    let headline = format!("Connects to Wi-Fi network \"{display_ssid}\" ({auth_label})");

    let mut fields = vec![
        MeaningField::new("Network (SSID)", display_ssid),
        MeaningField::new("Security", auth_label.clone()),
    ];
    if !password.is_empty() {
        fields.push(MeaningField::secret("Password", password.clone()));
    }
    if let Some(is_hidden) = hidden {
        fields.push(MeaningField::new(
            "Hidden SSID",
            if is_hidden { "Yes" } else { "No" },
        ));
    }

    let mut notes = Vec::new();
    if auth.eq_ignore_ascii_case("WEP") {
        notes.push("WEP is an outdated, insecure Wi-Fi encryption standard.".to_string());
    } else if auth.is_empty() || auth.eq_ignore_ascii_case("nopass") {
        notes.push("Open network with no Wi-Fi encryption password.".to_string());
    }
    if hidden == Some(true) {
        notes.push("Network does not broadcast its SSID publicly.".to_string());
    }

    let mut actions = Vec::new();
    if !password.is_empty() {
        actions.push(QuickAction::CopyText {
            label: "Copy Password".to_string(),
            text: password,
        });
    }
    if !ssid.is_empty() {
        actions.push(QuickAction::CopyText {
            label: "Copy SSID".to_string(),
            text: ssid,
        });
    }

    Some(BarcodeMeaning {
        category: MeaningCategory::WifiNetwork,
        headline,
        fields,
        format_note: format_note.to_string(),
        notes,
        actions,
    })
}

fn parse_otpauth(raw: &str, format_note: &str) -> Option<BarcodeMeaning> {
    let rest = strip_prefix_ci(raw, "otpauth://")?;
    let (otp_type, after_type) = rest.split_once('/')?;
    let (label_enc, query) = after_type.split_once('?').unwrap_or((after_type, ""));
    let label = percent_decode(label_enc);

    let mut secret = String::new();
    let mut issuer = String::new();
    let mut algorithm = "SHA1".to_string();
    let mut digits = "6".to_string();
    let mut period = "30".to_string();
    let mut counter = String::new();

    for (k, v) in parse_query_pairs(query) {
        match k.to_ascii_lowercase().as_str() {
            "secret" => secret = v,
            "issuer" => issuer = v,
            "algorithm" => algorithm = v.to_ascii_uppercase(),
            "digits" => digits = v,
            "period" => period = v,
            "counter" => counter = v,
            _ => {}
        }
    }

    let (label_issuer, account) = match label.split_once(':') {
        Some((i, a)) => (i.trim().to_string(), a.trim().to_string()),
        None => (String::new(), label.trim().to_string()),
    };
    let final_issuer = if !issuer.is_empty() {
        issuer
    } else {
        label_issuer
    };

    let mode_label = match otp_type.to_ascii_lowercase().as_str() {
        "totp" => "Time-based 2FA (TOTP)",
        "hotp" => "Counter-based 2FA (HOTP)",
        _ => "2FA Authenticator Key",
    };

    let headline = if !final_issuer.is_empty() && !account.is_empty() {
        format!("{mode_label} setup for {final_issuer} ({account})")
    } else if !final_issuer.is_empty() {
        format!("{mode_label} setup for {final_issuer}")
    } else {
        format!("{mode_label} setup key")
    };

    let mut fields = vec![MeaningField::new("Mode", mode_label)];
    if !final_issuer.is_empty() {
        fields.push(MeaningField::new("Service / Issuer", final_issuer));
    }
    if !account.is_empty() {
        fields.push(MeaningField::new("Account", account));
    }
    if !secret.is_empty() {
        fields.push(MeaningField::secret("Secret Key", secret.clone()));
    }
    fields.push(MeaningField::new(
        "Parameters",
        if otp_type.eq_ignore_ascii_case("hotp") && !counter.is_empty() {
            format!("{digits} digits • {algorithm} • counter {counter}")
        } else {
            format!("{digits} digits • {algorithm} • every {period}s")
        },
    ));

    let mut actions = Vec::new();
    if !secret.is_empty() {
        actions.push(QuickAction::CopyText {
            label: "Copy Secret".to_string(),
            text: secret,
        });
    }

    Some(BarcodeMeaning {
        category: MeaningCategory::TwoFactorAuth,
        headline,
        fields,
        format_note: format_note.to_string(),
        notes: vec![
            "Keep this 2FA secret private — anyone with it can generate your login codes."
                .to_string(),
        ],
        actions,
    })
}

fn parse_vcard(raw: &str, format_note: &str) -> Option<BarcodeMeaning> {
    if !raw.to_ascii_uppercase().contains("BEGIN:VCARD") {
        return None;
    }

    let mut full_name = String::new();
    let mut structured_name = String::new();
    let mut org = String::new();
    let mut title = String::new();
    let mut phones: Vec<(String, String)> = Vec::new();
    let mut emails: Vec<String> = Vec::new();
    let mut urls: Vec<String> = Vec::new();
    let mut addresses: Vec<String> = Vec::new();
    let mut note = String::new();

    for line in unfold_ical_lines(raw) {
        let Some((key_part, value_raw)) = line.split_once(':') else {
            continue;
        };
        let value = value_raw.trim();
        if value.is_empty() {
            continue;
        }
        let mut parts = key_part.split(';');
        let prop = parts.next().unwrap_or("").to_ascii_uppercase();
        let params: Vec<String> = parts.map(|p| p.to_ascii_uppercase()).collect();

        match prop.as_str() {
            "FN" => full_name = unescape_vcard(value),
            "N" => {
                // Family;Given;Additional;Prefix;Suffix
                let segs: Vec<&str> = value.split(';').collect();
                let given = segs.get(1).copied().unwrap_or("").trim();
                let family = segs.first().copied().unwrap_or("").trim();
                let combined = format!("{given} {family}").trim().to_string();
                if !combined.is_empty() {
                    structured_name = combined;
                }
            }
            "ORG" => org = unescape_vcard(value).replace(';', ", "),
            "TITLE" => title = unescape_vcard(value),
            "TEL" => {
                let kind = params
                    .iter()
                    .find_map(|p| p.strip_prefix("TYPE="))
                    .map(|s| s.to_lowercase())
                    .unwrap_or_else(|| "phone".to_string());
                phones.push((kind, value.to_string()));
            }
            "EMAIL" => emails.push(value.to_string()),
            "URL" => urls.push(value.to_string()),
            "ADR" => {
                let cleaned: Vec<String> = value
                    .split(';')
                    .map(|s| unescape_vcard(s.trim()))
                    .filter(|s| !s.is_empty())
                    .collect();
                if !cleaned.is_empty() {
                    addresses.push(cleaned.join(", "));
                }
            }
            "NOTE" => note = unescape_vcard(value),
            _ => {}
        }
    }

    let name = if !full_name.is_empty() {
        full_name
    } else {
        structured_name
    };
    let headline = if !name.is_empty() && !org.is_empty() {
        format!("Contact card for {name} ({org})")
    } else if !name.is_empty() {
        format!("Contact card for {name}")
    } else {
        "vCard contact information".to_string()
    };

    let mut fields = Vec::new();
    if !name.is_empty() {
        fields.push(MeaningField::new("Name", name));
    }
    if !org.is_empty() {
        fields.push(MeaningField::new("Organization", org));
    }
    if !title.is_empty() {
        fields.push(MeaningField::new("Title", title));
    }
    for (kind, phone) in &phones {
        let lbl = if kind == "phone" {
            "Phone".to_string()
        } else {
            format!("Phone ({kind})")
        };
        fields.push(MeaningField::new(lbl, phone.clone()));
    }
    for email in &emails {
        fields.push(MeaningField::new("Email", email.clone()));
    }
    for url in &urls {
        fields.push(MeaningField::new("Website", url.clone()));
    }
    for addr in &addresses {
        fields.push(MeaningField::new("Address", addr.clone()));
    }
    if !note.is_empty() {
        fields.push(MeaningField::new("Note", note));
    }

    let mut actions = Vec::new();
    if let Some(first_email) = emails.first() {
        actions.push(QuickAction::CopyText {
            label: "Copy Email".to_string(),
            text: first_email.clone(),
        });
    }
    if let Some((_, first_phone)) = phones.first() {
        actions.push(QuickAction::CopyText {
            label: "Copy Phone".to_string(),
            text: first_phone.clone(),
        });
    }
    if let Some(first_url) = urls.first() {
        if first_url.starts_with("http://") || first_url.starts_with("https://") {
            actions.push(QuickAction::OpenUrl {
                label: "Open Website".to_string(),
                url: first_url.clone(),
            });
        }
    }

    Some(BarcodeMeaning {
        category: MeaningCategory::ContactCard,
        headline,
        fields,
        format_note: format_note.to_string(),
        notes: Vec::new(),
        actions,
    })
}

fn parse_mecard(raw: &str, format_note: &str) -> Option<BarcodeMeaning> {
    let rest = strip_prefix_ci(raw, "MECARD:")?;
    let mut name = String::new();
    let mut org = String::new();
    let mut phones = Vec::new();
    let mut emails = Vec::new();
    let mut url = String::new();
    let mut addr = String::new();
    let mut note = String::new();

    for token in split_escaped(rest, ';') {
        if let Some((k, v)) = token.split_once(':') {
            let val = unescape_wifi(v.trim());
            if val.is_empty() {
                continue;
            }
            match k.to_ascii_uppercase().as_str() {
                "N" => {
                    // MECARD N:Last,First -> First Last
                    name = if let Some((last, first)) = val.split_once(',') {
                        format!("{} {}", first.trim(), last.trim()).trim().to_string()
                    } else {
                        val
                    };
                }
                "ORG" => org = val,
                "TEL" => phones.push(val),
                "EMAIL" => emails.push(val),
                "URL" => url = val,
                "ADR" => addr = val,
                "NOTE" => note = val,
                _ => {}
            }
        }
    }

    let headline = if !name.is_empty() {
        format!("Contact card (MECARD) for {name}")
    } else {
        "MECARD contact information".to_string()
    };

    let mut fields = Vec::new();
    if !name.is_empty() {
        fields.push(MeaningField::new("Name", name));
    }
    if !org.is_empty() {
        fields.push(MeaningField::new("Organization", org));
    }
    for p in &phones {
        fields.push(MeaningField::new("Phone", p.clone()));
    }
    for e in &emails {
        fields.push(MeaningField::new("Email", e.clone()));
    }
    if !url.is_empty() {
        fields.push(MeaningField::new("Website", url.clone()));
    }
    if !addr.is_empty() {
        fields.push(MeaningField::new("Address", addr));
    }
    if !note.is_empty() {
        fields.push(MeaningField::new("Note", note));
    }

    let mut actions = Vec::new();
    if let Some(p) = phones.first() {
        actions.push(QuickAction::CopyText {
            label: "Copy Phone".to_string(),
            text: p.clone(),
        });
    }
    if url.starts_with("http://") || url.starts_with("https://") {
        actions.push(QuickAction::OpenUrl {
            label: "Open Website".to_string(),
            url,
        });
    }

    Some(BarcodeMeaning {
        category: MeaningCategory::ContactCard,
        headline,
        fields,
        format_note: format_note.to_string(),
        notes: Vec::new(),
        actions,
    })
}

fn parse_calendar(raw: &str, format_note: &str) -> Option<BarcodeMeaning> {
    let upper = raw.to_ascii_uppercase();
    if !upper.contains("BEGIN:VEVENT") && !upper.contains("BEGIN:VCALENDAR") {
        return None;
    }

    let mut summary = String::new();
    let mut dtstart = String::new();
    let mut dtend = String::new();
    let mut location = String::new();
    let mut description = String::new();

    for line in unfold_ical_lines(raw) {
        let Some((key_part, value_raw)) = line.split_once(':') else {
            continue;
        };
        let prop = key_part
            .split(';')
            .next()
            .unwrap_or("")
            .to_ascii_uppercase();
        let value = value_raw.trim();
        match prop.as_str() {
            "SUMMARY" => summary = unescape_vcard(value),
            "DTSTART" => dtstart = format_ical_datetime(value),
            "DTEND" => dtend = format_ical_datetime(value),
            "LOCATION" => location = unescape_vcard(value),
            "DESCRIPTION" => description = unescape_vcard(value),
            _ => {}
        }
    }

    let headline = if !summary.is_empty() {
        format!("Calendar event: \"{summary}\"")
    } else {
        "Calendar event (iCalendar)".to_string()
    };

    let mut fields = Vec::new();
    if !summary.is_empty() {
        fields.push(MeaningField::new("Event", summary));
    }
    if !dtstart.is_empty() {
        fields.push(MeaningField::new("Starts", dtstart));
    }
    if !dtend.is_empty() {
        fields.push(MeaningField::new("Ends", dtend));
    }
    if !location.is_empty() {
        fields.push(MeaningField::new("Location", location));
    }
    if !description.is_empty() {
        fields.push(MeaningField::new("Description", description));
    }

    Some(BarcodeMeaning {
        category: MeaningCategory::CalendarEvent,
        headline,
        fields,
        format_note: format_note.to_string(),
        notes: Vec::new(),
        actions: Vec::new(),
    })
}

fn parse_email(raw: &str, format_note: &str) -> Option<BarcodeMeaning> {
    if let Some(rest) = strip_prefix_ci(raw, "mailto:") {
        let (to_part, query) = rest.split_once('?').unwrap_or((rest, ""));
        let to = percent_decode(to_part);
        let mut subject = String::new();
        let mut body = String::new();
        let mut cc = String::new();

        for (k, v) in parse_query_pairs(query) {
            match k.to_ascii_lowercase().as_str() {
                "subject" => subject = v,
                "body" => body = v,
                "cc" => cc = v,
                _ => {}
            }
        }

        let headline = if !subject.is_empty() {
            format!("Compose email to {to} — \"{subject}\"")
        } else {
            format!("Compose email to {to}")
        };

        let mut fields = vec![MeaningField::new("To", to.clone())];
        if !cc.is_empty() {
            fields.push(MeaningField::new("CC", cc));
        }
        if !subject.is_empty() {
            fields.push(MeaningField::new("Subject", subject));
        }
        if !body.is_empty() {
            fields.push(MeaningField::new("Body", body));
        }

        return Some(BarcodeMeaning {
            category: MeaningCategory::Email,
            headline,
            fields,
            format_note: format_note.to_string(),
            notes: Vec::new(),
            actions: vec![
                QuickAction::OpenUrl {
                    label: "Open Email App".to_string(),
                    url: raw.to_string(),
                },
                QuickAction::CopyText {
                    label: "Copy Address".to_string(),
                    text: to,
                },
            ],
        });
    }

    if let Some(rest) = strip_prefix_ci(raw, "MATMSG:") {
        let mut to = String::new();
        let mut subject = String::new();
        let mut body = String::new();
        for token in split_escaped(rest, ';') {
            if let Some((k, v)) = token.split_once(':') {
                let val = unescape_wifi(v);
                match k.to_ascii_uppercase().as_str() {
                    "TO" => to = val,
                    "SUB" => subject = val,
                    "BODY" => body = val,
                    _ => {}
                }
            }
        }
        let headline = format!("Compose email to {to}");
        let mut fields = vec![MeaningField::new("To", to.clone())];
        if !subject.is_empty() {
            fields.push(MeaningField::new("Subject", subject));
        }
        if !body.is_empty() {
            fields.push(MeaningField::new("Body", body));
        }
        return Some(BarcodeMeaning {
            category: MeaningCategory::Email,
            headline,
            fields,
            format_note: format_note.to_string(),
            notes: Vec::new(),
            actions: vec![QuickAction::CopyText {
                label: "Copy Address".to_string(),
                text: to,
            }],
        });
    }

    None
}

fn parse_sms(raw: &str, format_note: &str) -> Option<BarcodeMeaning> {
    let (prefix_type, rest) = if let Some(r) = strip_prefix_ci(raw, "smsto:") {
        ("smsto", r)
    } else if let Some(r) = strip_prefix_ci(raw, "sms:") {
        ("sms", r)
    } else {
        return None;
    };

    let (number, body) = if prefix_type == "smsto" {
        match rest.split_once(':') {
            Some((n, b)) => (n.trim().to_string(), b.trim().to_string()),
            None => (rest.trim().to_string(), String::new()),
        }
    } else {
        let (num_part, query) = rest.split_once('?').unwrap_or((rest, ""));
        let mut msg = String::new();
        for (k, v) in parse_query_pairs(query) {
            if k.eq_ignore_ascii_case("body") {
                msg = v;
            }
        }
        (num_part.trim().to_string(), msg)
    };

    let headline = if !body.is_empty() {
        format!("Send SMS to {number}: \"{}\"", truncate_chars(&body, 48))
    } else {
        format!("Send SMS message to {number}")
    };

    let mut fields = vec![MeaningField::new("Recipient", number.clone())];
    if !body.is_empty() {
        fields.push(MeaningField::new("Message", body));
    }

    Some(BarcodeMeaning {
        category: MeaningCategory::SmsMessage,
        headline,
        fields,
        format_note: format_note.to_string(),
        notes: Vec::new(),
        actions: vec![QuickAction::CopyText {
            label: "Copy Number".to_string(),
            text: number,
        }],
    })
}

fn parse_phone(raw: &str, format_note: &str) -> Option<BarcodeMeaning> {
    let rest = strip_prefix_ci(raw, "tel:")?;
    let number = percent_decode(rest.trim());
    if number.is_empty() {
        return None;
    }

    Some(BarcodeMeaning {
        category: MeaningCategory::PhoneNumber,
        headline: format!("Dial phone number {number}"),
        fields: vec![MeaningField::new("Phone Number", number.clone())],
        format_note: format_note.to_string(),
        notes: Vec::new(),
        actions: vec![QuickAction::CopyText {
            label: "Copy Number".to_string(),
            text: number,
        }],
    })
}

fn parse_geo(raw: &str, format_note: &str) -> Option<BarcodeMeaning> {
    let rest = strip_prefix_ci(raw, "geo:")?;
    let (coords_part, query_part) = rest.split_once('?').unwrap_or((rest, ""));
    let mut coords = coords_part.split(',');
    let lat_str = coords.next()?.trim();
    let lon_str = coords.next()?.trim();
    let lat: f64 = lat_str.parse().ok()?;
    let lon: f64 = lon_str.parse().ok()?;
    let alt = coords.next().map(str::trim).filter(|s| !s.is_empty());

    let mut query_label = String::new();
    for (k, v) in parse_query_pairs(query_part) {
        if k.eq_ignore_ascii_case("q") {
            query_label = v;
        }
    }

    let maps_url = format!("https://www.openstreetmap.org/?mlat={lat}&mlon={lon}#map=16/{lat}/{lon}");
    let headline = if !query_label.is_empty() {
        format!("Map pin at {lat:.5}, {lon:.5} ({query_label})")
    } else {
        format!("Map coordinates: {lat:.5}, {lon:.5}")
    };

    let mut fields = vec![
        MeaningField::new("Latitude", format!("{lat:.6}")),
        MeaningField::new("Longitude", format!("{lon:.6}")),
    ];
    if let Some(a) = alt {
        fields.push(MeaningField::new("Altitude", format!("{a} m")));
    }
    if !query_label.is_empty() {
        fields.push(MeaningField::new("Label", query_label));
    }

    Some(BarcodeMeaning {
        category: MeaningCategory::Location,
        headline,
        fields,
        format_note: format_note.to_string(),
        notes: Vec::new(),
        actions: vec![
            QuickAction::OpenUrl {
                label: "Open in Maps".to_string(),
                url: maps_url,
            },
            QuickAction::CopyText {
                label: "Copy Coords".to_string(),
                text: format!("{lat}, {lon}"),
            },
        ],
    })
}

fn parse_url(raw: &str, format_note: &str) -> Option<BarcodeMeaning> {
    let lower = raw.to_ascii_lowercase();
    let (scheme, after_scheme) = if lower.starts_with("https://") {
        ("HTTPS", &raw[8..])
    } else if lower.starts_with("http://") {
        ("HTTP", &raw[7..])
    } else if lower.starts_with("ftp://") {
        ("FTP", &raw[6..])
    } else {
        return None;
    };

    let (before_frag, fragment) = after_scheme.split_once('#').unwrap_or((after_scheme, ""));
    let (before_query, query) = before_frag.split_once('?').unwrap_or((before_frag, ""));
    let (authority, path) = match before_query.find('/') {
        Some(idx) => (&before_query[..idx], &before_query[idx..]),
        None => (before_query, "/"),
    };

    if authority.is_empty() || authority.contains(char::is_whitespace) {
        return None;
    }

    // Strip optional userinfo@ for display, flag if present.
    let (has_userinfo, host_port) = match authority.rsplit_once('@') {
        Some((_, hp)) => (true, hp),
        None => (false, authority),
    };
    let host = host_port.split(':').next().unwrap_or(host_port);

    let headline = format!("Opens {scheme} website {host}");
    let mut fields = vec![
        MeaningField::new("Domain", host_port),
        MeaningField::new("Protocol", scheme),
    ];
    if path != "/" {
        fields.push(MeaningField::new("Path", percent_decode(path)));
    }
    if !query.is_empty() {
        let pairs = parse_query_pairs(query);
        let summary = pairs
            .iter()
            .take(5)
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(", ");
        let suffix = if pairs.len() > 5 {
            format!(" (+{} more)", pairs.len() - 5)
        } else {
            String::new()
        };
        fields.push(MeaningField::new("Query", format!("{summary}{suffix}")));
    }
    if !fragment.is_empty() {
        fields.push(MeaningField::new("Anchor", format!("#{fragment}")));
    }

    let mut notes = Vec::new();
    if scheme == "HTTP" {
        notes.push("Unencrypted HTTP link (not HTTPS).".to_string());
    }
    if host.to_ascii_lowercase().contains("xn--") {
        notes.push(
            "Contains Punycode (internationalized domain) — verify destination before opening."
                .to_string(),
        );
    }
    if has_userinfo {
        notes.push(
            "Contains embedded credentials or '@' in authority — check carefully for phishing."
                .to_string(),
        );
    }

    Some(BarcodeMeaning {
        category: MeaningCategory::WebsiteUrl,
        headline,
        fields,
        format_note: format_note.to_string(),
        notes,
        actions: vec![
            QuickAction::OpenUrl {
                label: "Open in Browser".to_string(),
                url: raw.to_string(),
            },
            QuickAction::CopyText {
                label: "Copy URL".to_string(),
                text: raw.to_string(),
            },
        ],
    })
}

fn parse_crypto_payment(raw: &str, format_note: &str) -> Option<BarcodeMeaning> {
    let schemes = [
        ("bitcoin:", "Bitcoin (BTC)"),
        ("ethereum:", "Ethereum (ETH)"),
        ("lightning:", "Lightning Network"),
        ("upi://pay", "UPI Payment"),
        ("weixin://wxpay", "WeChat Pay"),
    ];
    let lower = raw.to_ascii_lowercase();
    let (_, name) = schemes.iter().find(|(p, _)| lower.starts_with(p))?;

    let (before_q, query) = raw.split_once('?').unwrap_or((raw, ""));
    let target = before_q.split_once(':').map(|(_, r)| r).unwrap_or(before_q);

    let mut fields = vec![MeaningField::new("Network / Scheme", *name)];
    if !target.is_empty() && !target.starts_with("//") {
        fields.push(MeaningField::new("Address", target));
    }
    for (k, v) in parse_query_pairs(query).into_iter().take(6) {
        fields.push(MeaningField::new(k, v));
    }

    Some(BarcodeMeaning {
        category: MeaningCategory::CryptoPayment,
        headline: format!("{name} payment request"),
        fields,
        format_note: format_note.to_string(),
        notes: vec!["Verify recipient address and amount before approving any payment.".to_string()],
        actions: vec![QuickAction::CopyText {
            label: "Copy Payment URI".to_string(),
            text: raw.to_string(),
        }],
    })
}

fn parse_retail_code(format: BarcodeFormat, raw: &str, format_note: &str) -> BarcodeMeaning {
    let digits_only: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    let check_ok = validate_gtin_check_digit(&digits_only);

    // Check for ISBN-13 (Bookland 978 / 979)
    if format == BarcodeFormat::EAN_13
        && digits_only.len() == 13
        && (digits_only.starts_with("978") || digits_only.starts_with("979"))
    {
        let formatted_isbn = format!(
            "{}-{}-{}-{}",
            &digits_only[0..3],
            &digits_only[3..4],
            &digits_only[4..12],
            &digits_only[12..13]
        );
        let mut fields = vec![
            MeaningField::new("ISBN-13", formatted_isbn),
            MeaningField::new("Prefix", format!("{} (Bookland ISBN)", &digits_only[0..3])),
            MeaningField::new("Check Digit", &digits_only[12..13]),
        ];
        if digits_only.starts_with("978") {
            if let Some(isbn10) = isbn13_to_isbn10(&digits_only) {
                fields.push(MeaningField::new("Equivalent ISBN-10", isbn10));
            }
        }

        let mut notes = Vec::new();
        if let Some(ok) = check_ok {
            notes.push(if ok {
                "Mod-10 check digit is valid.".to_string()
            } else {
                "Warning: Mod-10 check digit does not match!".to_string()
            });
        }

        return BarcodeMeaning {
            category: MeaningCategory::BookIsbn,
            headline: format!("Book ISBN-13 barcode ({digits_only})"),
            fields,
            format_note: format_note.to_string(),
            notes,
            actions: vec![QuickAction::CopyText {
                label: "Copy ISBN".to_string(),
                text: digits_only,
            }],
        };
    }

    let gs1_prefix = if format == BarcodeFormat::EAN_13 && digits_only.len() == 13 {
        Some(&digits_only[0..3])
    } else if format == BarcodeFormat::UPC_A && digits_only.len() == 12 {
        Some("000") // UPC-A is EAN-13 with leading 0 (USA & Canada)
    } else {
        None
    };

    let region = gs1_prefix.and_then(|p| {
        if format == BarcodeFormat::UPC_A {
            Some("USA & Canada (UPC-A)")
        } else {
            gs1_country_from_prefix(p)
        }
    });

    let headline = match region {
        Some(r) => format!(
            "{} retail product code • {r}",
            format_display_name(format)
        ),
        None => format!("{} retail product code ({raw})", format_display_name(format)),
    };

    let mut fields = vec![MeaningField::new("Product Number", raw)];
    if let Some(p) = gs1_prefix {
        if format == BarcodeFormat::EAN_13 {
            fields.push(MeaningField::new("GS1 Prefix", p));
        }
    }
    if let Some(r) = region {
        fields.push(MeaningField::new("Registered Region", r));
    }
    if let Some(last) = digits_only.chars().last() {
        let status = match check_ok {
            Some(true) => format!("{last} (Valid)"),
            Some(false) => format!("{last} (Invalid)"),
            None => last.to_string(),
        };
        fields.push(MeaningField::new("Check Digit", status));
    }

    let mut notes = Vec::new();
    if region.is_some() {
        notes.push(
            "GS1 prefix identifies the country where the barcode was registered, not necessarily where the product was manufactured."
                .to_string(),
        );
    }

    BarcodeMeaning {
        category: MeaningCategory::RetailProduct,
        headline,
        fields,
        format_note: format_note.to_string(),
        notes,
        actions: vec![QuickAction::CopyText {
            label: "Copy Code".to_string(),
            text: raw.to_string(),
        }],
    }
}

fn parse_json_summary(raw: &str, format_note: &str) -> Option<BarcodeMeaning> {
    if !(raw.starts_with('{') && raw.ends_with('}'))
        && !(raw.starts_with('[') && raw.ends_with(']'))
    {
        return None;
    }

    // Lightweight structural validation (balanced quotes/braces) without pulling in serde_json.
    let mut depth = 0i32;
    let mut in_str = false;
    let mut escaped = false;
    let mut key_count = 0usize;
    for ch in raw.chars() {
        if in_str {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            '"' => in_str = true,
            '{' | '[' => depth += 1,
            '}' | ']' => {
                depth -= 1;
                if depth < 0 {
                    return None;
                }
            }
            ':' if depth == 1 => key_count += 1,
            _ => {}
        }
    }
    if depth != 0 || in_str {
        return None;
    }

    let kind = if raw.starts_with('{') {
        format!("JSON object ({key_count} top-level keys)")
    } else {
        "JSON array payload".to_string()
    };

    Some(BarcodeMeaning {
        category: MeaningCategory::StructuredJson,
        headline: format!("Structured {kind}"),
        fields: vec![
            MeaningField::new("Structure", kind),
            MeaningField::new("Length", format!("{} bytes", raw.len())),
        ],
        format_note: format_note.to_string(),
        notes: Vec::new(),
        actions: vec![QuickAction::CopyText {
            label: "Copy JSON".to_string(),
            text: raw.to_string(),
        }],
    })
}

fn parse_generic(format: BarcodeFormat, raw: &str, format_note: &str) -> BarcodeMeaning {
    let char_count = raw.chars().count();
    let line_count = raw.lines().count().max(1);
    let is_numeric = !raw.is_empty() && raw.chars().all(|c| c.is_ascii_digit());
    let is_alnum_id = !raw.is_empty()
        && line_count == 1
        && char_count <= 64
        && raw
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'));

    let is_1d = matches!(
        format,
        BarcodeFormat::CODE_128
            | BarcodeFormat::CODE_39
            | BarcodeFormat::CODE_93
            | BarcodeFormat::ITF
            | BarcodeFormat::CODABAR
            | BarcodeFormat::RSS_14
            | BarcodeFormat::RSS_EXPANDED
            | BarcodeFormat::TELEPEN
    );

    let (category, headline) = if is_1d || is_alnum_id {
        (MeaningCategory::Identifier, truncate_chars(raw, 64))
    } else {
        (MeaningCategory::PlainText, truncate_chars(raw, 80))
    };

    let content_kind = if is_numeric {
        "Numeric"
    } else if raw.is_ascii() {
        "ASCII"
    } else {
        "UTF-8"
    };

    let details = if line_count > 1 {
        format!("{content_kind} • {char_count} chars • {line_count} lines")
    } else {
        format!("{content_kind} • {char_count} chars")
    };
    let mut fields = vec![MeaningField::new("Details", details)];

    // Special hint for ITF-14 shipping carton codes (14 digits + valid Mod-10 check digit).
    let mut notes = Vec::new();
    if format == BarcodeFormat::ITF && is_numeric && char_count == 14 {
        if let Some(ok) = validate_gtin_check_digit(raw) {
            fields.push(MeaningField::new("Packaging Indicator", &raw[0..1]));
            notes.push(if ok {
                "Matches ITF-14 (GTIN-14) shipping container format with valid check digit."
                    .to_string()
            } else {
                "14-digit ITF code (GTIN-14 check digit did not match).".to_string()
            });
        }
    }

    BarcodeMeaning {
        category,
        headline,
        fields,
        format_note: format_note.to_string(),
        notes,
        actions: vec![QuickAction::CopyText {
            label: "Copy Text".to_string(),
            text: raw.to_string(),
        }],
    }
}

/// Validates standard GS1 Mod-10 check digit (used by EAN-8, UPC-A, EAN-13, GTIN-14 / ITF-14).
pub fn validate_gtin_check_digit(digits: &str) -> Option<bool> {
    if !matches!(digits.len(), 8 | 12 | 13 | 14) || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let nums: Vec<u32> = digits
        .bytes()
        .map(|b| (b - b'0') as u32)
        .collect();
    let check = *nums.last()?;
    let body = &nums[..nums.len() - 1];
    // Weight alternates 3, 1, 3, 1... starting from the rightmost body digit.
    let sum: u32 = body
        .iter()
        .rev()
        .enumerate()
        .map(|(idx, &d)| if idx % 2 == 0 { d * 3 } else { d })
        .sum();
    let expected = (10 - (sum % 10)) % 10;
    Some(check == expected)
}

fn isbn13_to_isbn10(isbn13: &str) -> Option<String> {
    if isbn13.len() != 13 || !isbn13.starts_with("978") {
        return None;
    }
    let core = &isbn13[3..12];
    let mut sum: u32 = 0;
    for (i, b) in core.bytes().enumerate() {
        if !b.is_ascii_digit() {
            return None;
        }
        sum += (10 - i as u32) * ((b - b'0') as u32);
    }
    let rem = (11 - (sum % 11)) % 11;
    let check = if rem == 10 {
        'X'
    } else {
        char::from_digit(rem, 10)?
    };
    Some(format!("{core}{check}"))
}

fn gs1_country_from_prefix(prefix: &str) -> Option<&'static str> {
    let n: u32 = prefix.parse().ok()?;
    Some(match n {
        0..=19 | 30..=39 | 60..=139 => "USA & Canada",
        20..=29 => "In-store / Restricted Distribution",
        40..=49 => "In-store / Restricted Circulation",
        50..=59 => "Coupons",
        200..=299 => "In-store / Variable Weight Items",
        300..=379 => "France & Monaco",
        380 => "Bulgaria",
        383 => "Slovenia",
        385 => "Croatia",
        387 => "Bosnia & Herzegovina",
        400..=440 => "Germany",
        450..=459 | 490..=499 => "Japan",
        460..=469 => "Russia",
        470 => "Kyrgyzstan",
        471 => "Taiwan",
        474 => "Estonia",
        475 => "Latvia",
        476 => "Azerbaijan",
        477 => "Lithuania",
        478 => "Uzbekistan",
        479 => "Sri Lanka",
        480 => "Philippines",
        481 => "Belarus",
        482 => "Ukraine",
        484 => "Moldova",
        485 => "Armenia",
        486 => "Georgia",
        487 => "Kazakhstan",
        489 => "Hong Kong",
        500..=509 => "United Kingdom",
        520..=521 => "Greece",
        528 => "Lebanon",
        529 => "Cyprus",
        531 => "North Macedonia",
        535 => "Malta",
        539 => "Ireland",
        540..=549 => "Belgium & Luxembourg",
        560 => "Portugal",
        569 => "Iceland",
        570..=579 => "Denmark",
        590 => "Poland",
        594 => "Romania",
        599 => "Hungary",
        600..=601 => "South Africa",
        608 => "Bahrain",
        609 => "Mauritius",
        611 => "Morocco",
        613 => "Algeria",
        619 => "Tunisia",
        621 => "Syria",
        622 => "Egypt",
        625 => "Jordan",
        626 => "Iran",
        627 => "Kuwait",
        628 => "Saudi Arabia",
        629 => "United Arab Emirates",
        640..=649 => "Finland",
        690..=699 => "China",
        700..=709 => "Norway",
        729 => "Israel",
        730..=739 => "Sweden",
        740 => "Guatemala",
        741 => "El Salvador",
        742 => "Honduras",
        743 => "Nicaragua",
        744 => "Costa Rica",
        745 => "Panama",
        746 => "Dominican Republic",
        750 => "Mexico",
        754..=755 => "Canada",
        759 => "Venezuela",
        760..=769 => "Switzerland & Liechtenstein",
        770..=771 => "Colombia",
        773 => "Uruguay",
        775 => "Peru",
        777 => "Bolivia",
        779 => "Argentina",
        780 => "Chile",
        784 => "Paraguay",
        786 => "Ecuador",
        789..=790 => "Brazil",
        800..=839 => "Italy",
        840..=849 => "Spain & Andorra",
        850 => "Cuba",
        858 => "Slovakia",
        859 => "Czechia",
        860 => "Serbia",
        865 => "Mongolia",
        867 => "North Korea",
        868..=869 => "Turkey",
        870..=879 => "Netherlands",
        880 => "South Korea",
        884 => "Cambodia",
        885 => "Thailand",
        888 => "Singapore",
        890 => "India",
        893 => "Vietnam",
        896 => "Pakistan",
        899 => "Indonesia",
        900..=919 => "Austria",
        930..=939 => "Australia",
        940..=949 => "New Zealand",
        955 => "Malaysia",
        958 => "Macau",
        977 => "ISSN (Periodicals)",
        978..=979 => "ISBN (Books)",
        980 => "Refund Receipts",
        981..=984 => "GS1 Common Currency Coupons",
        990..=999 => "GS1 Coupons",
        _ => return None,
    })
}

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

fn split_escaped(input: &str, delim: char) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut escaped = false;
    for ch in input.chars() {
        if escaped {
            cur.push('\\');
            cur.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == delim {
            parts.push(std::mem::take(&mut cur));
        } else {
            cur.push(ch);
        }
    }
    if escaped {
        cur.push('\\');
    }
    if !cur.is_empty() {
        parts.push(cur);
    }
    parts
}

fn unescape_wifi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn unescape_vcard(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('n') | Some('N') => out.push('\n'),
                Some(other) => out.push(other),
                None => {}
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn unfold_ical_lines(raw: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for line in raw.replace("\r\n", "\n").lines() {
        if (line.starts_with(' ') || line.starts_with('\t')) && !lines.is_empty() {
            if let Some(last) = lines.last_mut() {
                last.push_str(line.trim_start());
            }
        } else {
            lines.push(line.to_string());
        }
    }
    lines
}

fn format_ical_datetime(raw: &str) -> String {
    // Handles YYYYMMDD or YYYYMMDDTHHMMSS[Z]
    let bytes = raw.as_bytes();
    if bytes.len() >= 15 && bytes[8] == b'T' {
        let utc = if raw.ends_with('Z') { " UTC" } else { "" };
        return format!(
            "{}-{}-{} {}:{}:{}{}",
            &raw[0..4],
            &raw[4..6],
            &raw[6..8],
            &raw[9..11],
            &raw[11..13],
            &raw[13..15],
            utc
        );
    }
    if bytes.len() == 8 && bytes.iter().all(|b| b.is_ascii_digit()) {
        return format!("{}-{}-{}", &raw[0..4], &raw[4..6], &raw[6..8]);
    }
    raw.to_string()
}

fn parse_query_pairs(query: &str) -> Vec<(String, String)> {
    query
        .split('&')
        .filter(|s| !s.is_empty())
        .map(|pair| match pair.split_once('=') {
            Some((k, v)) => (percent_decode(k), percent_decode(v)),
            None => (percent_decode(pair), String::new()),
        })
        .collect()
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut iter = s.chars();
    let collected: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wifi_qr() {
        let m = interpret_barcode(
            BarcodeFormat::QR_CODE,
            "WIFI:T:WPA;S:Coffee\\;Shop;P:latte\\:123;H:true;;",
        );
        assert_eq!(m.category, MeaningCategory::WifiNetwork);
        assert!(m.headline.contains("Coffee;Shop"));
        assert!(m.fields.iter().any(|f| f.label == "Password" && f.value == "latte:123" && f.secret));
        assert!(m.fields.iter().any(|f| f.label == "Hidden SSID" && f.value == "Yes"));
    }

    #[test]
    fn parses_url_and_flags_http() {
        let m = interpret_barcode(
            BarcodeFormat::QR_CODE,
            "http://example.com/item?id=42&ref=qr#details",
        );
        assert_eq!(m.category, MeaningCategory::WebsiteUrl);
        assert!(m.headline.contains("example.com"));
        assert!(m.notes.iter().any(|n| n.contains("Unencrypted HTTP")));
    }

    #[test]
    fn parses_vcard() {
        let vcard = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Ada Lovelace\r\nORG:Analytical Engines\r\nTEL;TYPE=CELL:+1-555-0199\r\nEMAIL:ada@example.org\r\nEND:VCARD";
        let m = interpret_barcode(BarcodeFormat::QR_CODE, vcard);
        assert_eq!(m.category, MeaningCategory::ContactCard);
        assert!(m.headline.contains("Ada Lovelace"));
        assert!(m.fields.iter().any(|f| f.value == "ada@example.org"));
    }

    #[test]
    fn parses_otpauth_totp() {
        let uri = "otpauth://totp/GitHub:octocat%40github.com?secret=JBSWY3DPEHPK3PXP&issuer=GitHub&digits=6&period=30";
        let m = interpret_barcode(BarcodeFormat::QR_CODE, uri);
        assert_eq!(m.category, MeaningCategory::TwoFactorAuth);
        assert!(m.headline.contains("GitHub"));
        assert!(m.fields.iter().any(|f| f.label == "Secret Key" && f.secret));
    }

    #[test]
    fn parses_isbn_and_ean13() {
        let book = interpret_barcode(BarcodeFormat::EAN_13, "9780131103627");
        assert_eq!(book.category, MeaningCategory::BookIsbn);
        assert!(book.fields.iter().any(|f| f.label == "Equivalent ISBN-10" && f.value == "0131103628"));

        let jp = interpret_barcode(BarcodeFormat::EAN_13, "4901234567894");
        assert_eq!(jp.category, MeaningCategory::RetailProduct);
        assert!(jp.headline.contains("Japan"));
        assert!(jp.fields.iter().any(|f| f.label == "Check Digit" && f.value.contains("Valid")));
    }

    #[test]
    fn parses_calendar_geo_sms_email_phone() {
        let cal = interpret_barcode(
            BarcodeFormat::QR_CODE,
            "BEGIN:VEVENT\nSUMMARY:Launch Review\nDTSTART:20261224T170000Z\nLOCATION:Room 4B\nEND:VEVENT",
        );
        assert_eq!(cal.category, MeaningCategory::CalendarEvent);
        assert!(cal.fields.iter().any(|f| f.value == "2026-12-24 17:00:00 UTC"));

        let geo = interpret_barcode(BarcodeFormat::QR_CODE, "geo:35.6762,139.6503?q=Tokyo");
        assert_eq!(geo.category, MeaningCategory::Location);
        assert!(geo.headline.contains("Tokyo"));

        let sms = interpret_barcode(BarcodeFormat::QR_CODE, "SMSTO:+15551234567:Hello there!");
        assert_eq!(sms.category, MeaningCategory::SmsMessage);
        assert!(sms.fields.iter().any(|f| f.value == "Hello there!"));

        let mail = interpret_barcode(
            BarcodeFormat::QR_CODE,
            "mailto:hi@example.com?subject=Hello%20World",
        );
        assert_eq!(mail.category, MeaningCategory::Email);
        assert!(mail.headline.contains("Hello World"));

        let tel = interpret_barcode(BarcodeFormat::QR_CODE, "tel:+1-800-555-0100");
        assert_eq!(tel.category, MeaningCategory::PhoneNumber);
    }
}
