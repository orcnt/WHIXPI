use whixpi_core::{
    ContentMode, GlossaryEntry, LanguageCode, PunctuationEngine, TimingStatus, WordRecord,
};
use whixpi_nlp::{
    TurkishNlpEngine, apply_glossary, apply_narrow_turkish_itn, apply_safe_turkish_grammar,
    detect_text_language, is_non_terminal_english_dot, is_non_terminal_turkish_dot,
    is_protected_tech_term, normalize_word_sequence_for_language, split_sentences_for_language,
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

fn timed(id: u32, word: &str, start: f64, end: f64, score: f64) -> WordRecord {
    WordRecord::from_raw(id, word.to_string(), Some(start), Some(end), Some(score))
}

fn ant1_extended_glossary() -> Vec<GlossaryEntry> {
    vec![
        entry("cloud", "Claude", false, true),
        entry("cloud desktop", "Claude Desktop", false, true),
        entry("claude desktop", "Claude Desktop", false, true),
        entry("cloud kod", "Claude Code", false, true),
        entry("claude kod", "Claude Code", false, true),
        entry("antropik", "Anthropic", false, true),
        entry("hiq", "Haiku", false, true),
        entry("fable", "Fable", false, true),
        entry("opus", "Opus", false, true),
        entry("rtx 4060 ti", "RTX 4060 Ti", false, true),
        entry("github", "GitHub", false, true),
    ]
}

fn assert_word_invariants(words: &[WordRecord]) {
    for (idx, w) in words.iter().enumerate() {
        assert_eq!(w.id, idx as u32 + 1, "word IDs must be strictly 1-based");
        assert!(!w.word.is_empty(), "word text must not be empty");
        assert!(
            !w.word.chars().any(char::is_whitespace),
            "word record '{}' must not contain whitespace",
            w.word
        );
        if let (Some(s), Some(e)) = (w.start, w.end) {
            assert!(e >= s, "word '{}' has end < start ({e} < {s})", w.word);
        }
    }
}

// 1. YouTube technology narration (real ANT1-style mixed TR/EN + multi-word glossary).
#[test]
fn yt_tech_narration_fixes_brand_phrases_without_corrupting_turkish_kod() -> TestResult {
    let glossary = ant1_extended_glossary();
    let raw = "  Bugün  antropik'in   cloud desktop  ve  cloud kod  araçlarını  rtx 4060 ti'da  denedik ,  ama  kod tarafı  ve  sohbetle kod  arasındaki fark  yüzde yirmi  civarında . ";
    let out = TurkishNlpEngine::normalize_text_for_language(
        raw,
        LanguageCode::Tr,
        ContentMode::Video,
        &glossary,
    );
    assert_eq!(
        out,
        "Bugün Anthropic'in Claude Desktop ve Claude Code araçlarını RTX 4060 Ti'da denedik, ama kod tarafı ve sohbetle kod arasındaki fark %20 civarında."
    );
    Ok(())
}

// 2. YouTube technology narration as timed WordRecords (Claude kod -> Claude Code, kod stays kod).
#[test]
fn yt_tech_word_sequence_preserves_timestamps_and_turkish_kod() -> TestResult {
    let glossary = ant1_extended_glossary();
    let words = vec![
        timed(1, "cloud", 0.0, 0.3, 0.91),
        timed(2, "kod", 0.3, 0.6, 0.87),
        timed(3, "ile", 0.6, 0.8, 0.98),
        timed(4, "kod", 0.8, 1.1, 0.95),
        timed(5, "tarafı,", 1.1, 1.6, 0.92),
        timed(6, "cloud", 1.7, 2.0, 0.90),
        timed(7, "desktop'un", 2.0, 2.6, 0.84),
        timed(8, "özelliği", 2.6, 3.2, 0.89),
        timed(9, "ve", 3.2, 3.3, 0.99),
        timed(10, "hiQ", 3.3, 3.7, 0.80),
        timed(11, "modeli.", 3.7, 4.2, 0.94),
    ];

    let out = normalize_word_sequence_for_language(
        &words,
        LanguageCode::Tr,
        ContentMode::Video,
        &glossary,
    );
    let tokens: Vec<&str> = out.iter().map(|w| w.word.as_str()).collect();
    assert_eq!(
        tokens,
        vec![
            "Claude",
            "Code",
            "ile",
            "kod",
            "tarafı,",
            "Claude",
            "Desktop'un",
            "özelliği",
            "ve",
            "Haiku",
            "modeli."
        ]
    );
    assert_word_invariants(&out);
    assert_eq!(
        (out[0].start, out[0].end, out[0].alignment_score),
        (Some(0.0), Some(0.3), Some(0.91))
    );
    assert_eq!(
        (out[1].start, out[1].end, out[1].alignment_score),
        (Some(0.3), Some(0.6), Some(0.87))
    );
    assert_eq!(
        (out[6].start, out[6].end, out[6].alignment_score),
        (Some(2.0), Some(2.6), Some(0.84))
    );
    assert_eq!(out[9].start, Some(3.3));
    Ok(())
}

// 3. Turkish apostrophe suffixes across proper nouns, GPU models, brands, and ordinals.
#[test]
fn turkish_apostrophe_suffixes_claude_gpu_github_and_100th() -> TestResult {
    let glossary = ant1_extended_glossary();
    let input = "Cloud'un güncellemesi, cloud’un notu, RTX 4060 Ti'da, GitHub'tan ve 100'üncü sürümde Anthropic'in katkısı.";
    let out = TurkishNlpEngine::normalize_text_for_language(
        input,
        LanguageCode::Tr,
        ContentMode::Video,
        &glossary,
    );
    assert_eq!(
        out,
        "Claude'un güncellemesi, Claude’un notu, RTX 4060 Ti'da, GitHub'tan ve 100'üncü sürümde Anthropic'in katkısı."
    );

    // Non-apostrophe continuation stays untouched under whole_word=true.
    assert_eq!(
        apply_glossary("cloudun githubtan icloud", &glossary),
        "cloudun githubtan icloud"
    );
    Ok(())
}

// 4. Multi-word GPU + apostrophe suffix inside WordRecord sequence preserves exact timestamps.
#[test]
fn multi_word_gpu_with_apostrophe_suffix_in_sequence() -> TestResult {
    let glossary = vec![entry("rtx 4060 ti", "RTX 4060 Ti", false, true)];
    let words = vec![
        timed(1, "rtx", 10.0, 10.4, 0.90),
        timed(2, "4060", 10.4, 10.9, 0.92),
        timed(3, "ti'da,", 10.9, 11.4, 0.85),
        timed(4, "v1.0.0-rc1", 11.5, 12.2, 0.99),
        timed(5, "çalıştı.", 12.2, 12.8, 0.96),
    ];
    let out = normalize_word_sequence_for_language(
        &words,
        LanguageCode::Tr,
        ContentMode::Video,
        &glossary,
    );
    let tokens: Vec<&str> = out.iter().map(|w| w.word.as_str()).collect();
    assert_eq!(
        tokens,
        vec!["RTX", "4060", "Ti'da,", "v1.0.0-rc1", "çalıştı."]
    );
    assert_word_invariants(&out);
    assert_eq!((out[0].start, out[0].end), (Some(10.0), Some(10.4)));
    assert_eq!((out[1].start, out[1].end), (Some(10.4), Some(10.9)));
    assert_eq!((out[2].start, out[2].end), (Some(10.9), Some(11.4)));
    Ok(())
}

// 5. Turkish ordinals, titles, and release versions in sentence splitting.
#[test]
fn turkish_sentence_splitting_protects_ordinals_titles_and_semver() -> TestResult {
    for tok in [
        "3.", "100.", "Dr.", "Prof.", "Doç.", "vb.", "vs.", "bkz.", "Ör.", "müh.", "uzm.",
    ] {
        assert!(
            is_non_terminal_turkish_dot(tok),
            "expected Turkish non-terminal token '{tok}'"
        );
    }

    let text = "Prof. Dr. Ahmet, 3. madde ve 100'üncü örnekte WHIXPI v1.0.0-rc1 sürümünü anlattı. Ardından Dr. Ayşe vb. detayları doğruladı! GitHub'tan indirdiniz mi?";
    assert_eq!(
        split_sentences_turkish(text),
        vec![
            "Prof. Dr. Ahmet, 3. madde ve 100'üncü örnekte WHIXPI v1.0.0-rc1 sürümünü anlattı.",
            "Ardından Dr. Ayşe vb. detayları doğruladı!",
            "GitHub'tan indirdiniz mi?",
        ]
    );
    Ok(())
}

// 6. Semver tag ending a sentence splits properly, while mid-sentence semver stays intact.
#[test]
fn semver_v1_0_0_rc1_mid_and_end_of_sentence_behavior() -> TestResult {
    let en = "We shipped v1.0.0-rc1 today. Next is v1.0.0-rc1. Then GA starts!";
    assert_eq!(
        split_sentences_for_language(en, LanguageCode::En),
        vec![
            "We shipped v1.0.0-rc1 today.",
            "Next is v1.0.0-rc1.",
            "Then GA starts!",
        ]
    );
    let tr = "Sürüm v1.0.0-rc1 hazır. Yayın v1.0.0-rc1. Notlar GitHub'tan okunabilir.";
    assert_eq!(
        split_sentences_for_language(tr, LanguageCode::Tr),
        vec![
            "Sürüm v1.0.0-rc1 hazır.",
            "Yayın v1.0.0-rc1.",
            "Notlar GitHub'tan okunabilir.",
        ]
    );
    Ok(())
}

// 7. Film dialogue mode preserves colloquial TR speech while applying spelling & ki rules.
#[test]
fn film_dialogue_tr_preserves_colloquial_but_fixes_unambiguous_spelling() -> TestResult {
    let dialogue = "Yapcam ama şimdi geliyom, gidiyom. Noldu bişey mi var? Herkez yalnış anladı, madem ki buradayız şöför de gelsin!";
    let out = TurkishNlpEngine::normalize_text_for_language(
        dialogue,
        LanguageCode::Tr,
        ContentMode::Film,
        &[],
    );
    assert_eq!(
        out,
        "Yapcam ama şimdi geliyom, gidiyom. Noldu bişey mi var? Herkes yanlış anladı, mademki buradayız şoför de gelsin!"
    );
    Ok(())
}

// 8. English film dialogue with contractions, stutter/ellipsis, and Turkish trap strings.
#[test]
fn film_dialogue_en_preserves_contractions_and_skips_turkish_rules() -> TestResult {
    let dialogue = "Look, i think i'm done here... Don't tell Dr. Smith it's yüzde yirmi or herkez, i'll check v1.0.0-rc1 myself!";
    let out = TurkishNlpEngine::normalize_text_for_language(
        dialogue,
        LanguageCode::En,
        ContentMode::Film,
        &[],
    );
    assert_eq!(
        out,
        "Look, I think I'm done here... Don't tell Dr. Smith it's yüzde yirmi or herkez, I'll check v1.0.0-rc1 myself!"
    );
    let sentences = split_sentences_for_language(&out, LanguageCode::En);
    assert_eq!(
        sentences,
        vec![
            "Look, I think I'm done here...",
            "Don't tell Dr. Smith it's yüzde yirmi or herkez, I'll check v1.0.0-rc1 myself!",
        ]
    );
    Ok(())
}

// 9. Podcast / academic lecture in Turkish with numbers, currency, ordinals, and tech terms.
#[test]
fn podcast_lecture_tr_handles_itn_currency_colloquial_and_academic_titles() -> TestResult {
    let lecture = "Prof. Dr. Mehmet 3. madde olarak açıkladı: yüzde otuz beş büyüme, yirmi dolar ve on beş lira bütçe. Yapcam dedim, biliyom ama madem ki yüzde 0 hata istiyoruz, 100'üncü testte dokuz dolar ve beş tl kaldı.";
    let out = TurkishNlpEngine::normalize_text_for_language(
        lecture,
        LanguageCode::Tr,
        ContentMode::Podcast,
        &[],
    );
    assert_eq!(
        out,
        "Prof. Dr. Mehmet 3. madde olarak açıkladı: %35 büyüme, 20 dolar ve 15 lira bütçe. Yapacağım dedim, biliyorum ama mademki %0 hata istiyoruz, 100'üncü testte dokuz dolar ve beş tl kaldı."
    );
    let sentences = split_sentences_turkish(&out);
    assert_eq!(sentences.len(), 2);
    Ok(())
}

// 10. Podcast / technical lecture in English stays pure even with Turkish-looking words.
#[test]
fn podcast_lecture_en_stays_pure_with_abbreviations_and_versions() -> TestResult {
    let lecture = "Prof. Dr. Jane met Mr. Lee Jr. at Acme Inc. on Jan. 5, e.g. for v1.0.0-rc1. It's ready, i've noted yüzde yirmi and madem ki for comparison.";
    let out = TurkishNlpEngine::normalize_text_for_language(
        lecture,
        LanguageCode::En,
        ContentMode::Podcast,
        &[],
    );
    assert_eq!(
        out,
        "Prof. Dr. Jane met Mr. Lee Jr. at Acme Inc. on Jan. 5, e.g. for v1.0.0-rc1. It's ready, I've noted yüzde yirmi and madem ki for comparison."
    );
    assert_eq!(
        split_sentences_for_language(&out, LanguageCode::En),
        vec![
            "Prof. Dr. Jane met Mr. Lee Jr. at Acme Inc. on Jan. 5, e.g. for v1.0.0-rc1.",
            "It's ready, I've noted yüzde yirmi and madem ki for comparison.",
        ]
    );
    Ok(())
}

// 11. Song lyrics (Music mode) in Turkish preserve slang/colloquial meter and timings.
#[test]
fn music_lyrics_tr_preserves_colloquial_meter_and_word_timings() -> TestResult {
    let words = vec![
        timed(1, "Gidiyom", 0.0, 0.7, 0.90),
        timed(2, "bu", 0.7, 0.9, 0.96),
        timed(3, "şehirden,", 0.9, 1.8, 0.88),
        timed(4, "istiyom", 2.0, 2.7, 0.91),
        timed(5, "ama", 2.7, 3.0, 0.97),
        timed(6, "yapıcam", 3.0, 3.8, 0.85),
        timed(7, "yüzde", 4.0, 4.5, 0.89),
        timed(8, "yüz", 4.5, 4.9, 0.93),
        timed(9, "değil", 4.9, 5.4, 0.94),
        timed(10, "bişey", 5.4, 6.0, 0.86),
        timed(11, "oldu.", 6.0, 6.6, 0.92),
    ];
    let out =
        normalize_word_sequence_for_language(&words, LanguageCode::Tr, ContentMode::Music, &[]);
    let tokens: Vec<&str> = out.iter().map(|w| w.word.as_str()).collect();
    assert_eq!(
        tokens,
        vec![
            "Gidiyom",
            "bu",
            "şehirden,",
            "istiyom",
            "ama",
            "yapıcam",
            "%100",
            "değil",
            "bişey",
            "oldu."
        ]
    );
    assert_word_invariants(&out);
    assert_eq!(
        (out[6].start, out[6].end, out[6].alignment_score),
        (Some(4.0), Some(4.9), Some(0.89))
    );
    Ok(())
}

// 12. Bilingual code-switching song lyrics in Music mode with Auto detection.
#[test]
fn music_lyrics_code_switching_auto_detects_turkish_and_keeps_en_phrases() -> TestResult {
    let lyric =
        "i'm running through İstanbul tonight, biliyom noldu ama yapcam yine, baby don't stop!";
    assert_eq!(detect_text_language(lyric), LanguageCode::Tr);
    let out = TurkishNlpEngine::normalize_text_for_language(
        lyric,
        LanguageCode::Auto,
        ContentMode::Music,
        &[],
    );
    // In Music+TR mode, colloquial words are preserved and English words stay untouched.
    assert_eq!(out, lyric);
    Ok(())
}

// 13. LanguageCode::En purity on standalone "i", contractions, Turkish ITN/grammar/ki traps.
#[test]
fn english_purity_blocks_all_turkish_rules_and_keeps_i_dot_safe() -> TestResult {
    let input = "i said i'm i've i'll i'd and item i.e. or i. with yüzde yirmi yirmi dolar on beş lira herkez herşey yapcam geliyom madem ki halbu ki çün ki";
    let out = TurkishNlpEngine::normalize_text_for_language(
        input,
        LanguageCode::En,
        ContentMode::Video,
        &[],
    );
    assert_eq!(
        out,
        "I said I'm I've I'll I'd and item i.e. or i. with yüzde yirmi yirmi dolar on beş lira herkez herşey yapcam geliyom madem ki halbu ki çün ki"
    );
    Ok(())
}

// 14. LanguageCode::En purity disables Turkish apostrophe suffix transparency in glossary.
#[test]
fn english_glossary_enforces_strict_boundaries_and_unicode_folding() -> TestResult {
    let glossary = vec![
        entry("claude", "Claude", false, true),
        entry("github", "GitHub", false, true),
        entry("intel", "Intel", false, true),
        entry("it", "IT", false, true),
        entry("rtx 4060 ti", "RTX 4060 Ti", false, true),
    ];
    let en_out = TurkishNlpEngine::normalize_text_for_language(
        "claude'un github'tan RTX 4060 ti'da it's INTEL and claude on github.",
        LanguageCode::En,
        ContentMode::Video,
        &glossary,
    );
    assert_eq!(
        en_out,
        "claude'un github'tan RTX 4060 ti'da it's Intel and Claude on GitHub."
    );
    Ok(())
}

// 15. LanguageCode::En purity in WordRecord sequence (multi-word glossary + Turkish trap words).
#[test]
fn english_word_sequence_skips_ki_itn_spelling_and_tr_apostrophes() -> TestResult {
    let glossary = vec![
        entry("open ai", "OpenAI", false, true),
        entry("github", "GitHub", false, true),
    ];
    let words = vec![
        timed(1, "i", 0.0, 0.1, 0.9),
        timed(2, "tested", 0.1, 0.4, 0.95),
        timed(3, "open", 0.4, 0.7, 0.91),
        timed(4, "ai", 0.7, 1.0, 0.88),
        timed(5, "on", 1.0, 1.1, 0.99),
        timed(6, "github'tan", 1.1, 1.7, 0.87),
        timed(7, "for", 1.7, 1.9, 0.95),
        timed(8, "yüzde", 1.9, 2.2, 0.82),
        timed(9, "yirmi,", 2.2, 2.6, 0.83),
        timed(10, "madem", 2.6, 2.9, 0.80),
        timed(11, "ki", 2.9, 3.1, 0.85),
        timed(12, "herşey", 3.1, 3.6, 0.84),
    ];
    let out = normalize_word_sequence_for_language(
        &words,
        LanguageCode::En,
        ContentMode::Video,
        &glossary,
    );
    let tokens: Vec<&str> = out.iter().map(|w| w.word.as_str()).collect();
    assert_eq!(
        tokens,
        vec![
            "I",
            "tested",
            "OpenAI",
            "on",
            "github'tan",
            "for",
            "yüzde",
            "yirmi,",
            "madem",
            "ki",
            "herşey"
        ]
    );
    assert_word_invariants(&out);
    // "open ai" -> "OpenAI" merged with min score 0.88 across 0.4..=1.0.
    assert_eq!(
        (out[2].start, out[2].end, out[2].alignment_score),
        (Some(0.4), Some(1.0), Some(0.88))
    );
    Ok(())
}

// 16. LanguageCode::Auto detection across diacritics, pure EN, ASCII TR, and code-switching.
#[test]
fn auto_language_detection_matrix_covers_tr_en_and_code_switching() -> TestResult {
    // Pure English -> En.
    assert_eq!(
        detect_text_language("This is RTX 4060 Ti running v1.0.0-rc1 and it's fast."),
        LanguageCode::En
    );
    // Pure English with 2+ markers beating 1 Turkish word -> En.
    assert_eq!(
        detect_text_language("This is ve the best release for you."),
        LanguageCode::En
    );
    // Single Turkish diacritic immediately forces Tr even inside English prose.
    assert_eq!(
        detect_text_language("This is the best release for İstanbul users."),
        LanguageCode::Tr
    );
    // ASCII-only Turkish with hint words -> Tr.
    assert_eq!(
        detect_text_language("Bu video ile Claude ve GPT cok hizli oldu."),
        LanguageCode::Tr
    );
    // Balanced 1 EN vs 1 TR tie without diacritics falls back conservatively to Tr.
    assert_eq!(
        detect_text_language("API endpoint is ready ve fast."),
        LanguageCode::Tr
    );
    // Empty / punctuation-only defaults to Tr.
    assert_eq!(detect_text_language("   ...  "), LanguageCode::Tr);
    Ok(())
}

// 17. Code-switching Auto pipeline end-to-end (EN sentence vs TR sentence).
#[test]
fn auto_language_pipeline_switches_cleanly_between_en_and_tr_segments() -> TestResult {
    let en_seg =
        "This is the RTX 4060 Ti with v1.0.0-rc1, and we don't run herkez or madem ki fixes here.";
    assert_eq!(detect_text_language(en_seg), LanguageCode::En);
    assert_eq!(
        TurkishNlpEngine::normalize_text_for_language(
            en_seg,
            LanguageCode::Auto,
            ContentMode::Video,
            &[],
        ),
        en_seg
    );

    // Per `lib.rs` contract, any Turkish diacritic (such as 'ü' in "yüzde") forces `Auto` -> `Tr`.
    let mixed_with_diacritic =
        "We benchmarked RTX 4060 Ti with v1.0.0-rc1, don't run yüzde yirmi or herkez fixes here.";
    assert_eq!(detect_text_language(mixed_with_diacritic), LanguageCode::Tr);
    assert_eq!(
        TurkishNlpEngine::normalize_text_for_language(
            mixed_with_diacritic,
            LanguageCode::Auto,
            ContentMode::Video,
            &[],
        ),
        "We benchmarked RTX 4060 Ti with v1.0.0-rc1, don't run %20 or herkes fixes here."
    );

    let tr_seg =
        "RTX 4060 Ti'da v1.0.0-rc1 denedik, yüzde yirmi hızlandı ve herkez bunu yapcam dedi.";
    assert_eq!(
        TurkishNlpEngine::normalize_text_for_language(
            tr_seg,
            LanguageCode::Auto,
            ContentMode::Video,
            &[],
        ),
        "RTX 4060 Ti'da v1.0.0-rc1 denedik, %20 hızlandı ve herkes bunu yapacağım dedi."
    );
    Ok(())
}

// 18. Multi-word glossary priority (3-word > 2-word > 1-word) and N->M timestamp distribution.
#[test]
fn multi_word_glossary_longest_match_and_span_redistribution() -> TestResult {
    let glossary = vec![
        entry("cloud", "Claude", false, true),
        entry("cloud code", "Claude Code", false, true),
        entry("cloud code cli", "Claude CLI", false, true),
        entry("git hub", "GitHub", false, true),
        entry("openai pro", "Open AI Pro", false, true),
    ];
    let words = vec![
        timed(1, "cloud", 0.0, 0.3, 0.9),
        timed(2, "code", 0.3, 0.6, 0.6),
        timed(3, "cli", 0.6, 1.0, 0.8),
        timed(4, "git", 1.1, 1.3, 0.95),
        timed(5, "hub'tan", 1.3, 1.8, 0.75),
        timed(6, "openai", 2.0, 2.5, 0.9),
        timed(7, "pro", 2.5, 3.0, 0.8),
    ];
    let out = normalize_word_sequence_for_language(
        &words,
        LanguageCode::Tr,
        ContentMode::Video,
        &glossary,
    );
    let tokens: Vec<&str> = out.iter().map(|w| w.word.as_str()).collect();
    assert_eq!(
        tokens,
        vec!["Claude", "CLI", "GitHub'tan", "Open", "AI", "Pro"]
    );
    assert_word_invariants(&out);
    // 3 -> 2 ("cloud code cli" -> "Claude CLI") spans 0.0..=1.0, min score = 0.6.
    assert_eq!((out[0].start, out[1].end), (Some(0.0), Some(1.0)));
    assert_eq!(out[0].end, out[1].start);
    assert_eq!(
        (out[0].alignment_score, out[1].alignment_score),
        (Some(0.6), Some(0.6))
    );
    // 2 -> 1 ("git hub'tan" -> "GitHub'tan") spans 1.1..=1.8, min score = 0.75.
    assert_eq!(
        (out[2].start, out[2].end, out[2].alignment_score),
        (Some(1.1), Some(1.8), Some(0.75))
    );
    // 2 -> 3 ("openai pro" -> "Open AI Pro") spans 2.0..=3.0, min score = 0.8.
    assert_eq!((out[3].start, out[5].end), (Some(2.0), Some(3.0)));
    assert_eq!(
        (
            out[3].alignment_score,
            out[4].alignment_score,
            out[5].alignment_score
        ),
        (Some(0.8), Some(0.8), Some(0.8))
    );
    Ok(())
}

// 19. Glossary multi-word phrases interrupted by punctuation or apostrophe mid-phrase do not match.
#[test]
fn multi_word_glossary_rejects_mid_phrase_punctuation_or_suffix() -> TestResult {
    let glossary = vec![
        entry("cloud", "Claude", false, true),
        entry("cloud kod", "Claude Code", false, true),
    ];
    let words = vec![
        timed(1, "cloud,", 0.0, 0.3, 0.9),
        timed(2, "kod", 0.4, 0.7, 0.9),
        timed(3, "cloud'un", 0.8, 1.2, 0.9),
        timed(4, "kod", 1.3, 1.6, 0.9),
    ];
    let out = normalize_word_sequence_for_language(
        &words,
        LanguageCode::Tr,
        ContentMode::Video,
        &glossary,
    );
    let tokens: Vec<&str> = out.iter().map(|w| w.word.as_str()).collect();
    assert_eq!(tokens, vec!["Claude,", "kod", "Claude'un", "kod"]);
    Ok(())
}

// 20. NFD decomposed Turkish characters normalize identically in casing, glossary, and pipeline.
#[test]
fn nfd_turkish_diacritics_and_combining_dot_fold_cleanly() -> TestResult {
    let nfd = "I\u{0307}stanbul'da c\u{0327}alıs\u{0327}an u\u{0308}ru\u{0308}nler ag\u{0306}ac\u{0327} gibi gu\u{0308}zel.";
    let glossary = vec![entry("I\u{0307}stanbul", "İstanbul", false, true)];
    let out = TurkishNlpEngine::normalize_text_for_language(
        nfd,
        LanguageCode::Tr,
        ContentMode::Video,
        &glossary,
    );
    assert_eq!(out, "İstanbul'da çalışan ürünler ağaç gibi güzel.");

    // Verify proper Turkish NFD casing helpers for dotted/dotless I.
    assert_eq!(tr_to_lowercase("I\u{0307}STANBUL"), "istanbul");
    assert_eq!(tr_to_uppercase("istanbul ışık"), "İSTANBUL IŞIK");
    assert_eq!(tr_titlecase("I\u{0307}ŞIK"), "İşık");
    Ok(())
}

// 21. Protected tech terms matrix (ASCII uppercase acronyms + mixed-case product names).
#[test]
fn protected_tech_terms_and_acronyms_stay_untouched_in_turkish_mode() -> TestResult {
    for term in [
        "Claude",
        "Anthropic",
        "OpenAI",
        "GPT",
        "Rust",
        "API",
        "VRAM",
        "ONNX",
        "GGUF",
        "CUDA",
        "DirectML",
        "CLI",
        "MCP",
        "GUI",
        "LLM",
        "ASR",
        "VAD",
        "CTC",
        "SRT",
        "VTT",
        "ASS",
        "LRC",
        "JSON",
        "CSV",
        "TOML",
        "FFmpeg",
        "Whisper",
        "Tauri",
        "Svelte",
        "GitHub",
        "macOS",
        "iPhone",
        "TypeScript",
        "JavaScript",
        "FastAPI",
        "Windows",
        "Linux",
        "SIMD",
    ] {
        assert!(
            is_protected_tech_term(term),
            "expected '{term}' to be protected"
        );
    }
    let sample = "CUDA DirectML ONNX GGUF MCP CLI RTX 4060 Ti'da v1.0.0-rc1 ve GitHub'tan.";
    assert_eq!(
        apply_safe_turkish_grammar(sample, ContentMode::Video),
        sample
    );
    assert_eq!(apply_narrow_turkish_itn(sample), sample);
    Ok(())
}

// 22. process_words_for_language in-place API preserves IDs/timings for both EN and TR length-changing fallback.
#[test]
fn process_words_in_place_preserves_ids_and_timings_on_en_and_tr() -> TestResult {
    let engine = TurkishNlpEngine::new();
    let glossary = vec![entry("cloud", "Claude", false, true)];

    let mut en_words = vec![
        timed(101, "i", 0.0, 0.2, 0.9),
        timed(102, "like", 0.2, 0.5, 0.92),
        timed(103, "cloud", 0.5, 0.9, 0.94),
        timed(104, "v1.0.0-rc1", 0.9, 1.5, 0.99),
    ];
    engine.process_words_for_language(
        &mut en_words,
        LanguageCode::En,
        ContentMode::Video,
        &glossary,
    );
    assert_eq!(
        en_words.iter().map(|w| w.word.as_str()).collect::<Vec<_>>(),
        vec!["I", "like", "Claude", "v1.0.0-rc1"]
    );
    assert_eq!(
        en_words.iter().map(|w| w.id).collect::<Vec<_>>(),
        vec![101, 102, 103, 104]
    );

    // When TR normalization changes token count ("herşey" -> "her şey"), slice length and IDs stay intact.
    let mut tr_words = vec![
        timed(201, "herşey", 0.0, 0.6, 0.9),
        timed(202, "cloud'un", 0.6, 1.2, 0.92),
    ];
    engine.process_words_for_language(
        &mut tr_words,
        LanguageCode::Tr,
        ContentMode::Video,
        &glossary,
    );
    assert_eq!(tr_words.len(), 2);
    assert_eq!(tr_words[0].id, 201);
    assert_eq!(tr_words[0].word, "her şey");
    assert_eq!(tr_words[1].id, 202);
    assert_eq!(tr_words[1].word, "Claude'un");
    Ok(())
}

// 23. English sentence splitter protects abbreviations, ordinals, and parenthesized refs.
#[test]
fn english_sentence_splitter_handles_titles_initials_and_parentheses() -> TestResult {
    for tok in [
        "Dr.", "Mr.", "Mrs.", "Ms.", "Prof.", "Jr.", "Sr.", "vs.", "etc.", "e.g.", "i.e.", "Inc.",
        "Jan.", "1.", "12.",
    ] {
        assert!(
            is_non_terminal_english_dot(tok),
            "expected English non-terminal token '{tok}'"
        );
    }
    let text = "“Dr. Smith said v1.0.0-rc1 beats v0.9 vs. earlier builds!” (see Fig. 2, e.g. 1. run) Yes, Mrs. Lee agreed.";
    assert_eq!(
        split_sentences_for_language(text, LanguageCode::En),
        vec![
            "“Dr. Smith said v1.0.0-rc1 beats v0.9 vs. earlier builds!”",
            "(see Fig. 2, e.g. 1. run) Yes, Mrs. Lee agreed.",
        ]
    );
    Ok(())
}

// 24. Real ANT1 Bitig residual snapshot: glossary fixes brands while known Faz 5 candidates remain documented.
#[test]
fn ant1_bitig_real_residual_baseline_and_idempotency() -> TestResult {
    let engine = TurkishNlpEngine::new();
    let glossary = ant1_extended_glossary();
    let sample = "Üçüncü videosu olan Antropik ve Cloud ile Cloud Desktop ve Cloud kod tarafı. Hızlıca girişirsek yeni yazışma kısımımız var. Kalesör kullan diyebilirsiniz. Ama siz Fable'dır, Opus'dur falan da seçebilirsiniz.";
    let once = TurkishNlpEngine::normalize_text_for_language(
        sample,
        LanguageCode::Tr,
        ContentMode::Video,
        &glossary,
    );
    // Current deterministic engine fixes Antropik, Cloud, Cloud Desktop, Cloud kod.
    // Known Faz 5 candidates (`kısımımız` -> `kısmımız`, `Kalesör` -> `Klasör`, `Opus'dur` -> `Opus'tur`)
    // are intentionally documented in Doc 19 and not yet mutated in src/.
    assert_eq!(
        once,
        "Üçüncü videosu olan Anthropic ve Claude ile Claude Desktop ve Claude Code tarafı. Hızlıca girişirsek yeni yazışma kısımımız var. Kalesör kullan diyebilirsiniz. Ama siz Fable'dır, Opus'dur falan da seçebilirsiniz."
    );
    // Idempotency via both direct call and PunctuationEngine trait.
    let twice = engine.process(&once, ContentMode::Video, &glossary)?;
    assert_eq!(twice, once);

    // Ensure untimed records are never fabricated when normalizing.
    let untimed = vec![
        WordRecord::from_raw(1, "cloud".into(), None, None, Some(0.5)),
        WordRecord::from_raw(2, "kod".into(), None, None, Some(0.5)),
    ];
    let norm_untimed = engine.normalize_word_records_for_language(
        &untimed,
        LanguageCode::Tr,
        ContentMode::Video,
        &glossary,
    );
    assert_eq!(norm_untimed[0].timing_status, TimingStatus::MissingBoth);
    assert_eq!(norm_untimed[1].timing_status, TimingStatus::MissingBoth);
    Ok(())
}
