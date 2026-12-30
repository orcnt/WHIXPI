use whixpi_core::{ContentMode, GlossaryEntry, PunctuationEngine, TimingStatus, WordRecord};
use whixpi_nlp::{
    TurkishNlpEngine, apply_glossary, apply_narrow_turkish_itn, apply_safe_turkish_grammar,
    is_non_terminal_turkish_dot, is_protected_tech_term, is_word_char, normalize_word_sequence,
    split_sentences_turkish, tr_titlecase, tr_to_lowercase, tr_to_uppercase,
};

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

fn entry(wrong: &str, correct: &str, case_sensitive: bool, whole_word: bool) -> GlossaryEntry {
    GlossaryEntry {
        wrong: wrong.to_string(),
        correct: correct.to_string(),
        case_sensitive,
        whole_word,
    }
}

#[test]
fn turkish_casing_roundtrips_dotted_and_dotless_i() -> TestResult {
    assert_eq!(tr_to_lowercase("İSTANBUL IŞIK"), "istanbul ışık");
    assert_eq!(tr_to_uppercase("istanbul ışık"), "İSTANBUL IŞIK");
    assert_eq!(tr_to_lowercase("I\u{0307}ZMİR"), "izmir");
    assert_eq!(tr_to_lowercase("I\u{0307}SPARTA"), "isparta");
    assert_eq!(tr_to_lowercase("ISPARTA"), "ısparta");
    assert_eq!(tr_to_uppercase("iyi ıslak ırmak"), "İYİ ISLAK IRMAK");
    assert_eq!(tr_to_lowercase("ÇĞÖŞÜ ÂÎÛ"), "çğöşü âîû");
    assert_eq!(tr_to_uppercase("çğöşü âîû"), "ÇĞÖŞÜ ÂÎÛ");
    Ok(())
}

#[test]
fn turkish_titlecase_preserves_diacritics_and_word_boundaries() -> TestResult {
    assert_eq!(
        tr_titlecase("istanbul'da ışık ve ısparta'nın ırmakları"),
        "İstanbul'Da Işık Ve Isparta'Nın Irmakları"
    );
    assert_eq!(tr_titlecase("İZMİR-ÇEŞME"), "İzmir-Çeşme");
    assert_eq!(tr_titlecase("çağrı_şifre"), "Çağrı_şifre");
    assert!(is_word_char('ğ'));
    assert!(is_word_char('_'));
    assert!(!is_word_char('\''));
    assert!(!is_word_char('.'));
    Ok(())
}

#[test]
fn ordinal_numbers_do_not_split_turkish_sentences() -> TestResult {
    for token in ["1.", "3.", "12.", "100."] {
        assert!(
            is_non_terminal_turkish_dot(token),
            "expected ordinal token '{token}' to be non-terminal"
        );
    }

    let s1 = "3. bölüm bugün yayına alındı.";
    assert_eq!(split_sentences_turkish(s1), vec![s1]);

    let s2 = "Yarışta 1. sırada tamamlayan ekip büyük başarı kazandı.";
    assert_eq!(split_sentences_turkish(s2), vec![s2]);

    let combined = "3. bölüm ile 1. sırada yer alan konu tamamlandı. Ardından 2. bölüm başladı!";
    assert_eq!(
        split_sentences_turkish(combined),
        vec![
            "3. bölüm ile 1. sırada yer alan konu tamamlandı.",
            "Ardından 2. bölüm başladı!",
        ]
    );
    Ok(())
}

#[test]
fn abbreviations_dr_prof_vb_never_split_sentences() -> TestResult {
    for abbr in [
        "Dr.", "Prof.", "Doç.", "vb.", "vs.", "Av.", "Ör.", "bkz.", "vd.", "syf.", "bk.", "müh.",
        "uzm.", "yrd.",
    ] {
        assert!(
            is_non_terminal_turkish_dot(abbr),
            "expected abbreviation '{abbr}' to be non-terminal"
        );
    }

    let text = "Prof. Dr. Ahmet 1. sırada ve 3. bölümde vb. konulara değindi.";
    assert_eq!(split_sentences_turkish(text), vec![text]);

    let multi =
        "Dr. Ahmet geldi. Prof. Dr. Ayşe ise 3. bölüm hakkında vb. notlar paylaştı! Hazır mıyız?";
    assert_eq!(
        split_sentences_turkish(multi),
        vec![
            "Dr. Ahmet geldi.",
            "Prof. Dr. Ayşe ise 3. bölüm hakkında vb. notlar paylaştı!",
            "Hazır mıyız?",
        ]
    );
    Ok(())
}

#[test]
fn quoted_parenthesized_and_ellipsis_sentence_boundaries() -> TestResult {
    let text = "“Prof. Dr. Ahmet geldi mi?” (bkz. 3. bölüm) Evet, geldi... Sonunda bitti!";
    assert_eq!(
        split_sentences_turkish(text),
        vec![
            "“Prof. Dr. Ahmet geldi mi?”",
            "(bkz. 3. bölüm) Evet, geldi...",
            "Sonunda bitti!",
        ]
    );
    assert!(split_sentences_turkish("   \t\r\n  ").is_empty());
    assert_eq!(
        split_sentences_turkish("Tek parça metin"),
        vec!["Tek parça metin"]
    );
    Ok(())
}

#[test]
fn glossary_applies_longest_match_regardless_of_order() -> TestResult {
    let glossary = vec![
        entry("cloud", "Claude", false, true),
        entry("cloud desktop", "Claude Desktop", false, true),
        entry("cloud desktop pro", "Claude Desktop Pro", false, true),
    ];

    let out = apply_glossary(
        "cloud desktop pro, cloud desktop ve cloud aynı anda test edildi.",
        &glossary,
    );
    assert_eq!(
        out,
        "Claude Desktop Pro, Claude Desktop ve Claude aynı anda test edildi."
    );
    Ok(())
}

#[test]
fn glossary_preserves_apostrophe_inflected_turkish_suffixes() -> TestResult {
    let glossary = vec![
        entry("cloud", "Claude", false, true),
        entry("antropik", "Anthropic", false, true),
    ];

    let straight = apply_glossary(
        "Cloud'un yeni sürümü Antropik'te geliştirildi; cloud'dan ve antropik'in notları.",
        &glossary,
    );
    assert_eq!(
        straight,
        "Claude'un yeni sürümü Anthropic'te geliştirildi; Claude'dan ve Anthropic'in notları."
    );

    let curly = apply_glossary("Cloud’un ve Antropik’te çalışıyoruz.", &glossary);
    assert_eq!(curly, "Claude’un ve Anthropic’te çalışıyoruz.");
    Ok(())
}

#[test]
fn glossary_respects_case_sensitivity_and_turkish_i_folding() -> TestResult {
    let glossary = vec![
        entry("API", "API-v2", true, true),
        entry("ışık", "IŞIK", false, true),
        entry("istanbul", "İstanbul", false, true),
        entry("İzmir", "İzmir İli", true, true),
    ];

    let out = apply_glossary(
        "API ve api ile Işık ve IŞIK; İSTANBUL ve izmir ile İzmir.",
        &glossary,
    );
    assert_eq!(
        out,
        "API-v2 ve api ile IŞIK ve IŞIK; İstanbul ve izmir ile İzmir İli."
    );

    // Combining dot above (NFD-style I + U+0307) must fold as Turkish dotted İ.
    let combined = apply_glossary("I\u{0307}STANBUL rehberi", &glossary);
    assert_eq!(combined, "İstanbul rehberi");
    Ok(())
}

#[test]
fn glossary_whole_word_vs_substring_and_empty_entry_guards() -> TestResult {
    let whole = vec![
        entry("", "IGNORED", false, true),
        entry("api", "API", false, true),
        entry("cloud", "Claude", false, true),
    ];
    assert_eq!(
        apply_glossary("api kapı cloud icloud cloudless", &whole),
        "API kapı Claude icloud cloudless"
    );

    let sub = vec![entry("vix", "WHIX", false, false)];
    assert_eq!(apply_glossary("vixpi ve myvix", &sub), "WHIXpi ve myWHIX");
    assert_eq!(apply_glossary("değişmez", &[]), "değişmez");
    assert_eq!(apply_glossary("", &whole), "");
    Ok(())
}

#[test]
fn film_and_music_modes_preserve_colloquial_turkish_speech() -> TestResult {
    let input =
        "Bugün yapıcam, yarın gelicem, şimdi geliyom, gidiyom, biliyom, istiyom; bişey noldu?";
    assert_eq!(apply_safe_turkish_grammar(input, ContentMode::Film), input);
    assert_eq!(apply_safe_turkish_grammar(input, ContentMode::Music), input);

    assert_eq!(
        TurkishNlpEngine::normalize_turkish_text("yapıcam ve gelicem", ContentMode::Film, &[]),
        "yapıcam ve gelicem"
    );
    assert_eq!(
        TurkishNlpEngine::normalize_turkish_text("yapıcam ve gelicem", ContentMode::Music, &[]),
        "yapıcam ve gelicem"
    );
    Ok(())
}

#[test]
fn video_and_podcast_modes_normalize_known_colloquial_forms_conservatively() -> TestResult {
    let input = "Bugün yapıcam, yarın gelicem ve şimdi geliyom, bişey noldu?";
    let expected = "Bugün yapacağım, yarın gelicem ve şimdi geliyorum, bir şey ne oldu?";

    assert_eq!(
        apply_safe_turkish_grammar(input, ContentMode::Video),
        expected
    );
    assert_eq!(
        apply_safe_turkish_grammar(input, ContentMode::Podcast),
        expected
    );

    // Unambiguous Turkish spelling & lexicalized `ki` fixes still apply in all modes.
    let spelling = "Madem ki herkez burada, yalnış ve orjinal döküman değil.";
    let fixed = "Mademki herkes burada, yanlış ve orijinal doküman değil.";
    assert_eq!(
        apply_safe_turkish_grammar(spelling, ContentMode::Video),
        fixed
    );
    assert_eq!(
        apply_safe_turkish_grammar(spelling, ContentMode::Film),
        fixed
    );
    Ok(())
}

#[test]
fn narrow_itn_never_corrupts_english_technical_terms_or_versions() -> TestResult {
    for term in [
        "Claude",
        "Anthropic",
        "OpenAI",
        "openai",
        "FastAPI",
        "GPT",
        "Rust",
        "API",
        "VRAM",
        "ONNX",
        "CUDA",
        "DirectML",
        "HTTP",
        "HTTPS",
        "UTF",
        "FFmpeg",
        "Whisper",
        "Tauri",
        "Svelte",
        "GitHub",
        "MCP",
        "CLI",
    ] {
        assert!(
            is_protected_tech_term(term),
            "expected tech term '{term}' to be protected"
        );
    }

    let tech_samples = [
        "Claude 4.5",
        "OpenAI 5",
        "RTX 4060",
        "UTF-8",
        "HTTP/2",
        "Claude 4.5 modeli RTX 4060 üzerinde UTF-8 ve HTTP/2 kullanır.",
        "ONNX CUDA DirectML JSON-RPC 2.0 ve VRAM.",
    ];
    for sample in tech_samples {
        assert_eq!(apply_narrow_turkish_itn(sample), sample);
        assert_eq!(
            TurkishNlpEngine::normalize_turkish_text(sample, ContentMode::Video, &[]),
            sample
        );
        assert_eq!(
            TurkishNlpEngine::normalize_turkish_text(sample, ContentMode::Podcast, &[]),
            sample
        );
    }
    Ok(())
}

#[test]
fn narrow_itn_converts_percent_and_currency_while_guarding_ordinals() -> TestResult {
    assert_eq!(apply_narrow_turkish_itn("yüzde yirmi artış"), "%20 artış");
    assert_eq!(apply_narrow_turkish_itn("yüzde üç yüz elli"), "%350");
    assert_eq!(
        apply_narrow_turkish_itn("yüzde 0.5 değil yüzde 42."),
        "yüzde 0.5 değil %42."
    );
    assert_eq!(apply_narrow_turkish_itn("yüzde 3. bölüm"), "yüzde 3. bölüm");
    assert_eq!(
        apply_narrow_turkish_itn("on lira ve yirmi beş euro"),
        "10 lira ve 25 euro"
    );
    assert_eq!(
        apply_narrow_turkish_itn("dokuz dolar ve beş tl"),
        "dokuz dolar ve beş tl"
    );
    assert_eq!(
        apply_narrow_turkish_itn("3. bölüm, 1. sırada, üçüncü video ve yüzde kaç?"),
        "3. bölüm, 1. sırada, üçüncü video ve yüzde kaç?"
    );
    Ok(())
}

#[test]
fn glossary_protected_ranges_block_grammar_and_itn_overrides() -> TestResult {
    let glossary = vec![
        entry("yapcam", "yapcam", false, true),
        entry("yüzde yirmi", "yüzde yirmi", false, true),
    ];

    let out = TurkishNlpEngine::normalize_turkish_text(
        "yapcam ama yüzde yirmi yerine yüzde otuz oldu.",
        ContentMode::Video,
        &glossary,
    );
    assert_eq!(out, "yapcam ama yüzde yirmi yerine %30 oldu.");
    Ok(())
}

#[test]
fn nfc_whitespace_and_punctuation_spacing_are_idempotent() -> TestResult {
    // Decomposed Turkish characters: ş = s + U+0327, ç = c + U+0327, İ = I + U+0307.
    let decomposed = "  I\u{0307}s\u{0327}te\t  c\u{0327}ok   gu\u{0308}zel ,  Claude 4.5  ! \n ";
    let first = TurkishNlpEngine::normalize_turkish_text(decomposed, ContentMode::Video, &[]);
    assert_eq!(first, "İşte çok güzel, Claude 4.5!");

    let second = TurkishNlpEngine::normalize_turkish_text(&first, ContentMode::Video, &[]);
    assert_eq!(second, first);

    let engine = TurkishNlpEngine::new();
    let trait_out = engine.process(
        "  antropik'te  RTX 4060  ,  yapıcam . ",
        ContentMode::Video,
        &[entry("antropik", "Anthropic", false, true)],
    )?;
    assert_eq!(trait_out, "Anthropic'te RTX 4060, yapacağım.");
    Ok(())
}

#[test]
fn full_pipeline_handles_mixed_turkish_tech_glossary_and_sentence_splitting() -> TestResult {
    let glossary = vec![
        entry("cloud", "Claude", false, true),
        entry("antropik", "Anthropic", false, true),
    ];
    let raw = "  Prof. Dr. Ahmet ,  3. bölümde   Antropik'te   Cloud'un  4.5  sürümünü   RTX 4060  ve  UTF-8  ile   yüzde yirmi  hızlandırdı .  Bu  yapıcam  dediği   vb.  işler bitti ! ";
    let normalized = TurkishNlpEngine::normalize_turkish_text(raw, ContentMode::Video, &glossary);
    assert_eq!(
        normalized,
        "Prof. Dr. Ahmet, 3. bölümde Anthropic'te Claude'un 4.5 sürümünü RTX 4060 ve UTF-8 ile %20 hızlandırdı. Bu yapacağım dediği vb. işler bitti!"
    );

    let sentences = TurkishNlpEngine::split_sentences_turkish(&normalized);
    assert_eq!(
        sentences,
        vec![
            "Prof. Dr. Ahmet, 3. bölümde Anthropic'te Claude'un 4.5 sürümünü RTX 4060 ve UTF-8 ile %20 hızlandırdı.",
            "Bu yapacağım dediği vb. işler bitti!",
        ]
    );
    Ok(())
}

fn timed_word(id: u32, word: &str, start: f64, end: f64, score: f64) -> WordRecord {
    WordRecord::from_raw(id, word.to_string(), Some(start), Some(end), Some(score))
}

fn ant1_glossary() -> Vec<GlossaryEntry> {
    vec![
        entry("Cloud", "Claude", false, true),
        entry("cloud desktop", "Claude Desktop", false, true),
        entry("cloud desktop pro", "Claude Desktop Pro", false, true),
        entry("antropik", "Anthropic", false, true),
        entry("open ai", "OpenAI", false, true),
        entry("openai", "OpenAI", false, true),
    ]
}

#[test]
fn glossary_apostrophe_variants_and_nfc_dot_safety() -> TestResult {
    let glossary = ant1_glossary();
    let input = "Cloud'un yeni planı, Cloud'a geçiş, cloud'un notu, Cloud’un sesi, antropik'in ve OpenAI'nin raporu.";
    let out = apply_glossary(input, &glossary);
    assert_eq!(
        out,
        "Claude'un yeni planı, Claude'a geçiş, Claude'un notu, Claude’un sesi, Anthropic'in ve OpenAI'nin raporu."
    );

    // Decomposed I + U+0307 must fold identically to precomposed İ.
    let tr_glossary = vec![entry("I\u{0307}stanbul", "İstanbul", false, true)];
    assert_eq!(
        apply_glossary("I\u{0307}STANBUL'un ve istanbul'da", &tr_glossary),
        "İstanbul'un ve İstanbul'da"
    );
    // Bare word continuation without apostrophe must still be rejected under whole_word: true.
    assert_eq!(
        apply_glossary("Cloudun icloud", &glossary),
        "Cloudun icloud"
    );
    Ok(())
}

#[test]
fn word_sequence_multi_word_glossary_preserves_or_merges_timestamps() -> TestResult {
    let engine = TurkishNlpEngine::new();
    let glossary = ant1_glossary();

    let words = vec![
        timed_word(10, "cloud", 1.0, 1.4, 0.91),
        timed_word(11, "desktop'un,", 1.4, 2.0, 0.87),
        timed_word(12, "open", 2.1, 2.4, 0.95),
        timed_word(13, "ai'nin", 2.4, 2.9, 0.82),
        timed_word(14, "cloud,", 3.0, 3.3, 0.90),
        timed_word(15, "desktop", 3.4, 3.8, 0.92),
    ];

    let out = engine.normalize_word_records(&words, ContentMode::Video, &glossary);
    let texts: Vec<&str> = out.iter().map(|w| w.word.as_str()).collect();
    assert_eq!(
        texts,
        vec!["Claude", "Desktop'un,", "OpenAI'nin", "Claude,", "desktop"]
    );
    let ids: Vec<u32> = out.iter().map(|w| w.id).collect();
    assert_eq!(ids, vec![1, 2, 3, 4, 5]);

    // Same-count phrase preserves each word's individual timestamp and score.
    assert_eq!(
        (out[0].start, out[0].end, out[0].alignment_score),
        (Some(1.0), Some(1.4), Some(0.91))
    );
    assert_eq!(
        (out[1].start, out[1].end, out[1].alignment_score),
        (Some(1.4), Some(2.0), Some(0.87))
    );

    // 2->1 merge takes first.start, last.end, and min(scores).
    assert_eq!(
        (out[2].start, out[2].end, out[2].alignment_score),
        (Some(2.1), Some(2.9), Some(0.82))
    );
    assert!(out.iter().all(|w| !w.word.chars().any(char::is_whitespace)));
    Ok(())
}

#[test]
fn word_sequence_phrase_matches_ascii_tech_case_and_three_to_two_distribution() -> TestResult {
    let glossary = vec![
        entry("open ai", "OpenAI", false, true),
        entry("cloud desktop ultra", "Claude Ultra", false, true),
    ];
    let words = vec![
        timed_word(1, "Open", 0.0, 0.3, 0.9),
        timed_word(2, "AI'nin", 0.3, 0.8, 0.7),
        timed_word(3, "cloud", 1.0, 1.4, 0.8),
        timed_word(4, "desktop", 1.4, 1.8, 0.6),
        timed_word(5, "ultra", 1.8, 2.1, 0.9),
    ];
    let out = normalize_word_sequence(&words, ContentMode::Video, &glossary);
    let texts: Vec<&str> = out.iter().map(|w| w.word.as_str()).collect();
    assert_eq!(texts, vec!["OpenAI'nin", "Claude", "Ultra"]);
    assert_eq!(
        (out[0].start, out[0].end, out[0].alignment_score),
        (Some(0.0), Some(0.8), Some(0.7))
    );
    // 3->2 distributes 1.0..=2.1 across 6 ("Claude") and 5 ("Ultra") chars, min score = 0.6.
    assert_eq!(out[1].start, Some(1.0));
    assert_eq!(out[1].end, out[2].start);
    assert_eq!(out[2].end, Some(2.1));
    assert_eq!(out[1].alignment_score, Some(0.6));
    assert_eq!(out[2].alignment_score, Some(0.6));
    Ok(())
}

#[test]
fn word_sequence_narrow_itn_preserves_currency_timestamps_and_ordinals() -> TestResult {
    let words = vec![
        timed_word(1, "yüzde", 0.0, 0.4, 0.94),
        timed_word(2, "yirmi", 0.4, 0.8, 0.88),
        timed_word(3, "artış,", 0.8, 1.2, 0.90),
        timed_word(4, "yirmi", 1.3, 1.6, 0.91),
        timed_word(5, "dolar", 1.6, 2.0, 0.85),
        timed_word(6, "ve", 2.0, 2.1, 0.99),
        timed_word(7, "on", 2.1, 2.3, 0.92),
        timed_word(8, "beş", 2.3, 2.6, 0.84),
        timed_word(9, "lira.", 2.6, 3.0, 0.95),
        timed_word(10, "dokuz", 3.1, 3.4, 0.90),
        timed_word(11, "lira", 3.4, 3.7, 0.90),
        timed_word(12, "yüzde", 3.8, 4.1, 0.90),
        timed_word(13, "3.", 4.1, 4.3, 0.90),
        timed_word(14, "madde", 4.3, 4.7, 0.90),
    ];

    let out = normalize_word_sequence(&words, ContentMode::Video, &[]);
    let texts: Vec<&str> = out.iter().map(|w| w.word.as_str()).collect();
    assert_eq!(
        texts,
        vec![
            "%20", "artış,", "20", "dolar", "ve", "15", "lira.", "dokuz", "lira", "yüzde", "3.",
            "madde"
        ]
    );
    // "yüzde yirmi" merged.
    assert_eq!(
        (out[0].start, out[0].end, out[0].alignment_score),
        (Some(0.0), Some(0.8), Some(0.88))
    );
    // "yirmi dolar" keeps each word's exact timestamp.
    assert_eq!(
        (out[2].start, out[2].end, out[2].alignment_score),
        (Some(1.3), Some(1.6), Some(0.91))
    );
    assert_eq!(
        (out[3].start, out[3].end, out[3].alignment_score),
        (Some(1.6), Some(2.0), Some(0.85))
    );
    // "on beş lira" merges number words into "15" and keeps "lira." timestamp intact.
    assert_eq!(
        (out[5].start, out[5].end, out[5].alignment_score),
        (Some(2.1), Some(2.6), Some(0.84))
    );
    assert_eq!(
        (out[6].start, out[6].end, out[6].alignment_score),
        (Some(2.6), Some(3.0), Some(0.95))
    );
    assert!(out.iter().all(|w| !w.word.chars().any(char::is_whitespace)));
    Ok(())
}

#[test]
fn word_sequence_ki_joins_and_proportional_word_splits_have_no_spaces() -> TestResult {
    let words = vec![
        timed_word(1, "Madem", 0.0, 0.4, 0.93),
        timed_word(2, "ki", 0.4, 0.6, 0.81),
        timed_word(3, "herşey,", 0.7, 1.3, 0.90),
        timed_word(4, "hiçbirşey", 1.4, 2.3, 0.86),
        timed_word(5, "yapcam", 2.4, 2.9, 0.88),
        timed_word(6, "bişey", 3.0, 3.6, 0.84),
    ];

    let video = normalize_word_sequence(&words, ContentMode::Video, &[]);
    let video_texts: Vec<&str> = video.iter().map(|w| w.word.as_str()).collect();
    assert_eq!(
        video_texts,
        vec![
            "Mademki",
            "her",
            "şey,",
            "hiçbir",
            "şey",
            "yapacağım",
            "bir",
            "şey"
        ]
    );
    assert_eq!(
        (video[0].start, video[0].end, video[0].alignment_score),
        (Some(0.0), Some(0.6), Some(0.81))
    );
    // "herşey," (3:3 letter ratio, punctuation excluded) -> 0.7..=1.0 and 1.0..=1.3.
    assert_eq!((video[1].start, video[1].end), (Some(0.7), Some(1.0)));
    assert_eq!((video[2].start, video[2].end), (Some(1.0), Some(1.3)));
    // "hiçbirşey" (6:3 letter ratio) -> 1.4..=2.0 and 2.0..=2.3.
    assert_eq!((video[3].start, video[3].end), (Some(1.4), Some(2.0)));
    assert_eq!((video[4].start, video[4].end), (Some(2.0), Some(2.3)));
    assert!(
        video
            .iter()
            .all(|w| !w.word.chars().any(char::is_whitespace))
    );

    // Film mode keeps colloquial words intact while still fixing unambiguous spelling/ki.
    let film = normalize_word_sequence(&words, ContentMode::Film, &[]);
    let film_texts: Vec<&str> = film.iter().map(|w| w.word.as_str()).collect();
    assert_eq!(
        film_texts,
        vec!["Mademki", "her", "şey,", "hiçbir", "şey", "yapcam", "bişey"]
    );
    Ok(())
}

#[test]
fn word_sequence_split_never_fabricates_missing_or_invalid_timings() -> TestResult {
    let words = vec![
        WordRecord::from_raw(1, "herşey".into(), None, None, Some(0.5)),
        WordRecord::from_raw(2, "birşey".into(), Some(1.0), None, Some(0.6)),
        WordRecord::from_raw(3, "hiçbirşey".into(), None, Some(2.0), Some(0.7)),
        WordRecord::from_raw(4, "herşey".into(), Some(3.0), Some(2.5), Some(0.8)),
    ];
    let out = normalize_word_sequence(&words, ContentMode::Video, &[]);
    assert_eq!(out.len(), 8);
    // MissingBoth stays MissingBoth on both parts.
    assert_eq!(out[0].timing_status, TimingStatus::MissingBoth);
    assert_eq!(out[1].timing_status, TimingStatus::MissingBoth);
    // MissingEnd preserves start only on the first split part.
    assert_eq!((out[2].start, out[2].end), (Some(1.0), None));
    assert_eq!((out[3].start, out[3].end), (None, None));
    // MissingStart preserves end only on the last split part.
    assert_eq!((out[4].start, out[4].end), (None, None));
    assert_eq!((out[5].start, out[5].end), (None, Some(2.0)));
    // InvalidTiming is preserved on the first part without duplicating invalid spans.
    assert_eq!(out[6].timing_status, TimingStatus::InvalidTiming);
    assert_eq!(out[7].timing_status, TimingStatus::MissingBoth);
    Ok(())
}

#[test]
fn word_sequence_glossary_blocks_itn_and_handles_presplit_whitespace() -> TestResult {
    let glossary = vec![
        entry("yüzde yirmi", "yüzde yirmi", false, true),
        entry("dolar", "USD", false, true),
        entry("yapcam", "yapcam", false, true),
    ];
    let words = vec![
        timed_word(1, "yüzde yirmi", 0.0, 0.8, 0.9),
        timed_word(2, "yirmi", 1.0, 1.4, 0.9),
        timed_word(3, "dolar", 1.4, 1.8, 0.9),
        timed_word(4, "yapcam", 2.0, 2.5, 0.9),
        timed_word(5, "yüzde", 2.6, 2.9, 0.9),
        timed_word(6, "otuz", 2.9, 3.3, 0.8),
    ];
    let out = normalize_word_sequence(&words, ContentMode::Video, &glossary);
    let texts: Vec<&str> = out.iter().map(|w| w.word.as_str()).collect();
    assert_eq!(
        texts,
        vec!["yüzde", "yirmi", "yirmi", "USD", "yapcam", "%30"]
    );
    assert!(out.iter().all(|w| !w.word.chars().any(char::is_whitespace)));
    Ok(())
}

#[test]
fn word_sequence_ant1_120s_full_realistic_transcript() -> TestResult {
    let engine = TurkishNlpEngine::new();
    let glossary = ant1_glossary();
    let raw_tokens = [
        "Cloud",
        "Desktop",
        "ile",
        "Cloud'un",
        "yeni",
        "özelliği",
        "Antropik",
        "tarafından",
        "yüzde",
        "yirmi",
        "hızlandı,",
        "fiyatı",
        "yirmi",
        "dolar",
        "ya",
        "da",
        "on",
        "beş",
        "lira.",
        "Madem",
        "ki",
        "herşey",
        "açık,",
        "3.",
        "madde",
        "de",
        "OpenAI'nin",
        "API",
        "sınırını",
        "anlatıyor.",
    ];
    let words: Vec<WordRecord> = raw_tokens
        .iter()
        .enumerate()
        .map(|(i, tok)| {
            let start = (i as f64) * 0.4;
            timed_word(i as u32 + 1, tok, start, start + 0.38, 0.92)
        })
        .collect();

    let out = engine.normalize_word_records(&words, ContentMode::Video, &glossary);
    let texts: Vec<&str> = out.iter().map(|w| w.word.as_str()).collect();
    assert_eq!(
        texts,
        vec![
            "Claude",
            "Desktop",
            "ile",
            "Claude'un",
            "yeni",
            "özelliği",
            "Anthropic",
            "tarafından",
            "%20",
            "hızlandı,",
            "fiyatı",
            "20",
            "dolar",
            "ya",
            "da",
            "15",
            "lira.",
            "Mademki",
            "her",
            "şey",
            "açık,",
            "3.",
            "madde",
            "de",
            "OpenAI'nin",
            "API",
            "sınırını",
            "anlatıyor.",
        ]
    );
    // Strict sequential 1-based IDs, no empty tokens, no internal whitespace, monotonic timings.
    for (idx, w) in out.iter().enumerate() {
        assert_eq!(w.id, idx as u32 + 1);
        assert!(!w.word.is_empty());
        assert!(!w.word.chars().any(char::is_whitespace));
        assert_eq!(w.timing_status, TimingStatus::Timed);
        if let (Some(s), Some(e)) = (w.start, w.end) {
            assert!(e >= s);
        }
    }
    Ok(())
}
