use serde_json::json;

use super::*;

fn video(title: &str, uploader: &str) -> RawMeta {
    RawMeta {
        title: Some(title.into()),
        uploader: Some(uploader.into()),
        ..RawMeta::default()
    }
}

/// `(video title, uploader) → (artist, title)` for plain music videos (no music fields).
#[test]
fn video_titles() {
    let cases: &[(&str, &str, Option<&str>, &str)] = &[
        // The spec's example: artist doubled by the old file name, trailing REMASTERED.
        (
            "Afterhours - Male di miele - Hai paura del buio？ REMASTERED",
            "Afterhours",
            Some("Afterhours"),
            "Male di miele - Hai paura del buio？",
        ),
        (
            "Muse - Uprising [Official Video]",
            "Muse",
            Some("Muse"),
            "Uprising",
        ),
        ("Radiohead - Creep", "Radiohead", Some("Radiohead"), "Creep"),
        (
            "Nirvana - Smells Like Teen Spirit (Official Music Video)",
            "NirvanaVEVO",
            Some("Nirvana"),
            "Smells Like Teen Spirit",
        ),
        (
            "Queen – Bohemian Rhapsody (Official Video Remastered)",
            "Queen Official",
            Some("Queen"),
            "Bohemian Rhapsody",
        ),
        (
            "Daft Punk - Get Lucky (Official Audio) ft. Pharrell Williams, Nile Rodgers",
            "Daft Punk",
            Some("Daft Punk"),
            "Get Lucky ft. Pharrell Williams, Nile Rodgers",
        ),
        (
            "Subsonica - Tutti i miei sbagli (Videoclip)",
            "Subsonica",
            Some("Subsonica"),
            "Tutti i miei sbagli",
        ),
        (
            "Verdena - Luna (Videoclip Ufficiale)",
            "Verdena",
            Some("Verdena"),
            "Luna",
        ),
        (
            "Marlene Kuntz - Nuotando nell'aria (Testo/Lyrics)",
            "mk",
            Some("Marlene Kuntz"),
            "Nuotando nell'aria",
        ),
        (
            "Litfiba - El Diablo (Remastered 2012)",
            "Litfiba",
            Some("Litfiba"),
            "El Diablo",
        ),
        (
            "Litfiba - Lulù e Marlene (Remastered)",
            "Litfiba",
            Some("Litfiba"),
            "Lulù e Marlene",
        ),
        (
            "CCCP - Emilia paranoica - HQ",
            "x",
            Some("CCCP"),
            "Emilia paranoica",
        ),
        (
            "Bluvertigo - Altre forme di vita [OFFICIAL VIDEO]",
            "Bluvertigo",
            Some("Bluvertigo"),
            "Altre forme di vita",
        ),
        (
            "Placebo - Every You Every Me (Visual)",
            "Placebo",
            Some("Placebo"),
            "Every You Every Me",
        ),
        (
            "Linkin Park - Numb (Official Lyric Video)",
            "Linkin Park",
            Some("Linkin Park"),
            "Numb",
        ),
        (
            "Coldplay - Yellow (Official Video) [4K]",
            "Coldplay",
            Some("Coldplay"),
            "Yellow",
        ),
        (
            "Arctic Monkeys - Do I Wanna Know? (Official Video) | HD",
            "ArcticMonkeysVEVO",
            Some("Arctic Monkeys"),
            "Do I Wanna Know?",
        ),
        (
            "The Cure - Lovesong HQ",
            "The Cure",
            Some("The Cure"),
            "Lovesong",
        ),
        (
            "Franco Battiato - La cura (Official Video)",
            "Franco Battiato",
            Some("Franco Battiato"),
            "La cura",
        ),
        (
            "Vasco Rossi - \"Albachiara\"",
            "Vasco Rossi",
            Some("Vasco Rossi"),
            "Albachiara",
        ),
        (
            "Lucio Battisti — Emozioni (Audio ufficiale)",
            "x",
            Some("Lucio Battisti"),
            "Emozioni",
        ),
        (
            "Lana Del Rey - Video Games",
            "Lana Del Rey",
            Some("Lana Del Rey"),
            "Video Games",
        ),
        (
            "Massive Attack - Teardrop (Live at Glastonbury)",
            "x",
            Some("Massive Attack"),
            "Teardrop (Live at Glastonbury)",
        ),
        (
            "Gorillaz - Feel Good Inc. (Official Video) (feat. De La Soul)",
            "x",
            Some("Gorillaz"),
            "Feel Good Inc. (feat. De La Soul)",
        ),
        (
            "Pink Floyd - Wish You Were Here (2011 Remaster)",
            "Pink Floyd",
            Some("Pink Floyd"),
            "Wish You Were Here",
        ),
        (
            "Joy Division - Love Will Tear Us Apart [Official HD Remastered Video]",
            "x",
            Some("Joy Division"),
            "Love Will Tear Us Apart",
        ),
        (
            "Moderat - A New Error (Visualizer)",
            "x",
            Some("Moderat"),
            "A New Error",
        ),
        (
            "Portishead - Glory Box (Official Video) 【HD】",
            "x",
            Some("Portishead"),
            "Glory Box",
        ),
        (
            "Afterhours - Quello che non c'è (Official Video) - Remastered 2023",
            "Afterhours",
            Some("Afterhours"),
            "Quello che non c'è",
        ),
        (
            "Bjork - Joga (Official Music Video) [HD Remastered]",
            "björk",
            Some("Bjork"),
            "Joga",
        ),
        ("Tool - Schism (Audio)", "x", Some("Tool"), "Schism"),
        ("Interpol - Evil (Lyrics)", "x", Some("Interpol"), "Evil"),
        (
            "Fabrizio De André - Il pescatore (Testo)",
            "x",
            Some("Fabrizio De André"),
            "Il pescatore",
        ),
        (
            "Diodato - Fai rumore (Official Video - Sanremo 2020)",
            "Diodato",
            Some("Diodato"),
            "Fai rumore",
        ),
        (
            "Mina - Se telefonando M/V",
            "Mina",
            Some("Mina"),
            "Se telefonando M/V",
        ),
        ("Artist -- Song", "x", Some("Artist"), "Song"),
        // No separator: the uploader is the artist.
        (
            "Teardrop",
            "Massive Attack - Topic",
            Some("Massive Attack"),
            "Teardrop",
        ),
        (
            "Hurt (Official Video)",
            "JohnnyCashVEVO",
            Some("JohnnyCash"),
            "Hurt",
        ),
        ("Creep REMASTERED", "Radiohead", Some("Radiohead"), "Creep"),
        (
            "Clair de Lune",
            "Claude Debussy",
            Some("Claude Debussy"),
            "Clair de Lune",
        ),
        (
            "Video Games",
            "Lana Del Rey",
            Some("Lana Del Rey"),
            "Video Games",
        ),
        (
            "1979 (Remastered 2012)",
            "Smashing Pumpkins",
            Some("Smashing Pumpkins"),
            "1979",
        ),
        ("“Heroes”", "David Bowie", Some("David Bowie"), "Heroes"),
        // Everything is noise: keep the raw title rather than an empty one.
        (
            "Official Video HD",
            "Someone",
            Some("Someone"),
            "Official Video HD",
        ),
        (
            "(Official Video)",
            "Someone",
            Some("Someone"),
            "(Official Video)",
        ),
        // Separator with nothing on one side.
        (" - Song", "Up", Some("Up"), "- Song"),
        ("Artist - (Official Video)", "Up", Some("Up"), "Artist"),
    ];
    for &(title, uploader, artist, want) in cases {
        let got = resolve_meta(&video(title, uploader), "id");
        assert_eq!(
            (got.artist.as_deref(), got.title.as_str()),
            (artist, want),
            "{title:?} by {uploader:?}"
        );
    }
}

#[test]
fn music_fields_win() {
    let raw = RawMeta {
        title: Some("Afterhours - Male di miele (Official Video)".into()),
        uploader: Some("Afterhours - Topic".into()),
        artist: Some("Afterhours".into()),
        track: Some("Male di miele".into()),
        album: Some("Hai paura del buio?".into()),
        release_year: Some(1997),
        upload_date: Some("20150101".into()),
        ..RawMeta::default()
    };
    assert_eq!(
        resolve_meta(&raw, "id"),
        TrackMeta {
            title: "Male di miele".into(),
            artist: Some("Afterhours".into()),
            album: Some("Hai paura del buio?".into()),
            year: Some(1997),
        }
    );

    // A track without an artist takes the uploader.
    let raw = RawMeta {
        track: Some("Teardrop".into()),
        uploader: Some("Massive Attack - Topic".into()),
        ..RawMeta::default()
    };
    let m = resolve_meta(&raw, "id");
    assert_eq!(
        (m.artist.as_deref(), m.title.as_str()),
        (Some("Massive Attack"), "Teardrop")
    );

    // An artist without a track: the title is parsed, the artist kept.
    let raw = RawMeta {
        title: Some("Muse - Uprising (Official Video)".into()),
        artist: Some("MUSE".into()),
        ..RawMeta::default()
    };
    let m = resolve_meta(&raw, "id");
    assert_eq!(
        (m.artist.as_deref(), m.title.as_str()),
        (Some("MUSE"), "Uprising")
    );
}

#[test]
fn year_and_fallbacks() {
    let mut raw = video("Song", "Up");
    raw.upload_date = Some("20091231".into());
    assert_eq!(resolve_meta(&raw, "id").year, Some(2009));
    raw.upload_date = Some("bad".into());
    assert_eq!(resolve_meta(&raw, "id").year, None);
    raw.release_year = Some(0);
    assert_eq!(resolve_meta(&raw, "id").year, None);

    // No title, no uploader: the fallback id is the title.
    let m = resolve_meta(&RawMeta::default(), " abc123 ");
    assert_eq!(
        m,
        TrackMeta {
            title: "abc123".into(),
            ..TrackMeta::default()
        }
    );
    // The channel stands in for a missing uploader.
    let raw = RawMeta {
        title: Some("Song".into()),
        channel: Some("ChanVEVO".into()),
        ..RawMeta::default()
    };
    assert_eq!(resolve_meta(&raw, "id").artist.as_deref(), Some("Chan"));
}

#[test]
fn from_json() {
    let raw = RawMeta::from_json(&json!({
        "title": "T", "uploader": "", "channel": "C", "artists": ["A", " ", "B"],
        "track": null, "album": 3, "release_year": 1999, "upload_date": "20200101",
        "extra": true
    }));
    assert_eq!(
        raw,
        RawMeta {
            title: Some("T".into()),
            uploader: None,
            channel: Some("C".into()),
            artist: Some("A, B".into()),
            track: None,
            album: None,
            release_year: Some(1999),
            upload_date: Some("20200101".into()),
        }
    );
    let raw = RawMeta::from_json(&json!({"artist": "X", "artists": ["Y"]}));
    assert_eq!(raw.artist.as_deref(), Some("X"));
    assert_eq!(
        RawMeta::from_json(&json!("not an object")),
        RawMeta::default()
    );
}
