use super::looks_garbled;

#[test]
fn replacement_private_use_and_control_chars_at_five_percent_are_garbled() {
    for broken in [
        '\u{FFFD}',
        '\u{E000}',
        '\u{F8FF}',
        '\u{F0000}',
        '\u{10FFFD}',
        '\u{0}',
    ] {
        let clean = "a".repeat(76);
        assert!(
            looks_garbled(&format!("{clean}{}", broken.to_string().repeat(4))),
            "{broken:?}"
        );
        assert!(
            !looks_garbled(&format!("{clean}a{}", broken.to_string().repeat(3))),
            "{broken:?}"
        );
    }
}

#[test]
fn fewer_than_80_non_whitespace_chars_are_never_garbled() {
    for (count, garbled) in [(79, false), (80, true)] {
        let text = format!("{}\n \t", "\u{FFFD} ".repeat(count));
        assert_eq!(looks_garbled(&text), garbled, "{count}");
    }
}

#[test]
fn script_changes_inside_a_word_at_five_percent_are_garbled() {
    for ch in "бԱאبअঅਅઅଅஅఅಅഅඅกກཀကაក".chars() {
        assert!(
            looks_garbled(&format!("α{ch}α{ch}α{}", "a".repeat(75))),
            "{ch}"
        );
        assert!(
            !looks_garbled(&format!("α{ch}α{ch}{}", "a".repeat(76))),
            "{ch}"
        );
    }
    for pair in ["aα", "aб", "あ한", "한あ", "α1б", "α б", "αሀб"] {
        let text = format!("{}{}", format!("{pair} ").repeat(20), "a".repeat(80));
        assert!(!looks_garbled(&text), "{pair:?}");
    }
    assert!(looks_garbled(&format!(
        "{}{}",
        "あα".repeat(20),
        "a".repeat(80)
    )));
}

#[test]
fn three_non_latin_scripts_each_over_three_percent_are_garbled() {
    let word = |unit: &str, count: usize| format!("{} ", unit.repeat(count));
    let latin = |count: usize| format!("{} ", "a".repeat(count));
    let three = format!(
        "{}{}{}{}",
        word("α", 3),
        word("б", 3),
        word("ب", 3),
        latin(91)
    );
    let two = format!(
        "{}{}{}{}",
        word("α", 3),
        word("б", 3),
        word("ب", 2),
        latin(92)
    );
    let latin_scripts = format!("{}{}{}", word("é", 30), word("ạ", 30), latin(40));
    assert!(looks_garbled(&three));
    assert!(!looks_garbled(&two));
    assert!(!looks_garbled(&latin_scripts));
}

#[test]
fn mojibake_without_hiragana_is_garbled() {
    for marker in ["縺", "繝", "繧", "ｮ", "\u{FF71}", "\u{FF9F}"] {
        let mojibake = format!("{}{}", marker.repeat(16), "a".repeat(64));
        let with_hiragana = format!("{}{}{}", marker.repeat(20), "あ".repeat(2), "a".repeat(78));
        let one_hiragana = format!("{}あ{}", marker.repeat(20), "a".repeat(79));
        let sparse = format!("{}{}", marker.repeat(15), "a".repeat(65));
        assert!(looks_garbled(&mojibake), "{marker}");
        assert!(!looks_garbled(&with_hiragana), "{marker}");
        assert!(looks_garbled(&one_hiragana), "{marker}");
        assert!(!looks_garbled(&sparse), "{marker}");
    }
}

#[test]
fn ordinary_prose_in_thirteen_languages_is_not_garbled() {
    let samples = [
        (
            "Japanese",
            "国立国会図書館は、日本で出版されたすべての出版物を収集し、保存しています。利用者は館内の端末で資料を検索し、閲覧を申し込むことができます。古い雑誌や新聞の多くはデジタル化されており、インターネットを通じて自宅からも読めるようになりました。ただし、著作権が切れていない資料の一部は、館内でしか閲覧できません。カタカナのデータベースやオンラインサービスについては、窓口の職員が丁寧に案内してくれますので、気軽に相談してください。",
        ),
        (
            "English",
            "The library collects every book published in the country and keeps it for future readers. Visitors can search the catalogue on terminals in the reading rooms and ask staff to bring items from the stacks. Many old magazines and newspapers have been digitised, so people can now read them from home over the internet.",
        ),
        (
            "Korean",
            "국립중앙도서관은 국내에서 발행된 모든 출판물을 수집하고 보존합니다. 이용자는 열람실의 단말기로 자료를 검색하고 서고에 있는 자료의 열람을 신청할 수 있습니다. 오래된 잡지와 신문의 상당수는 디지털화되어 이제는 집에서도 인터넷으로 읽을 수 있습니다. 다만 저작권이 남아 있는 일부 자료는 도서관 안에서만 볼 수 있습니다. 데이터베이스나 온라인 서비스에 관해 궁금한 점이 있으면 안내 데스크의 직원이 친절하게 도와줍니다. 도서관은 매주 월요일에 쉬고, 그 밖의 날에는 오전 아홉 시부터 오후 여덟 시까지 문을 엽니다.",
        ),
        (
            "Chinese",
            "国家图书馆收藏了国内出版的所有图书，并为后来的读者妥善保存。读者可以在阅览室的终端上检索目录，并请工作人员从书库中取出资料。许多旧杂志和报纸已经完成数字化，人们现在可以在家里通过互联网阅读。不过，仍受著作权保护的部分资料只能在馆内阅览。如果对数据库或在线服务有疑问，服务台的工作人员会耐心地提供帮助。图书馆每周一闭馆，其余时间从早上九点开放到晚上八点，节假日的开放时间会提前在网站上公布。欢迎大家前来参观。",
        ),
        (
            "Russian",
            "Национальная библиотека собирает все книги, изданные в стране, и хранит их для будущих читателей. Посетители могут искать издания в каталоге на терминалах читальных залов и заказывать материалы из хранилища. Многие старые журналы и газеты уже оцифрованы, поэтому их можно читать из дома через интернет.",
        ),
        (
            "Arabic",
            "تجمع المكتبة الوطنية كل الكتب التي تنشر في البلاد وتحفظها للقراء في المستقبل. يستطيع الزوار البحث في الفهرس من خلال الأجهزة الموجودة في قاعات القراءة وطلب المواد من المخازن. وقد تمت رقمنة كثير من المجلات والصحف القديمة، فأصبح بإمكان الناس قراءتها من بيوتهم عبر الإنترنت.",
        ),
        (
            "Greek",
            "Η Εθνική Βιβλιοθήκη συλλέγει όλα τα βιβλία που εκδίδονται στη χώρα και τα διατηρεί για τους μελλοντικούς αναγνώστες. Οι επισκέπτες μπορούν να αναζητούν στον κατάλογο από τα τερματικά των αναγνωστηρίων και να ζητούν υλικό από τις αποθήκες. Πολλά παλιά περιοδικά και εφημερίδες έχουν ψηφιοποιηθεί.",
        ),
        (
            "Hebrew",
            "הספרייה הלאומית אוספת את כל הספרים שיוצאים לאור בארץ ושומרת אותם לטובת הקוראים בעתיד. המבקרים יכולים לחפש בקטלוג במסופים שבאולמות הקריאה ולבקש פריטים מן המחסנים. רבים מכתבי העת והעיתונים הישנים כבר עברו דיגיטציה, ולכן אפשר לקרוא אותם מהבית דרך האינטרנט.",
        ),
        (
            "Hindi",
            "राष्ट्रीय पुस्तकालय देश में प्रकाशित होने वाली सभी पुस्तकों को इकट्ठा करता है और उन्हें भविष्य के पाठकों के लिए सुरक्षित रखता है। आगंतुक वाचनालय में लगे टर्मिनलों पर सूची खोज सकते हैं और भंडार से सामग्री मंगवा सकते हैं। कई पुरानी पत्रिकाएँ और समाचार पत्र अब डिजिटल हो चुके हैं, इसलिए लोग उन्हें घर से इंटरनेट पर पढ़ सकते हैं।",
        ),
        (
            "Vietnamese",
            "Thư viện Quốc gia thu thập tất cả các cuốn sách được xuất bản trong nước và lưu giữ chúng cho những thế hệ độc giả sau này. Khách đến thăm có thể tra cứu mục lục trên các máy tính trong phòng đọc và yêu cầu nhân viên mang tài liệu từ kho ra. Nhiều tạp chí và báo cũ đã được số hóa.",
        ),
        (
            "French",
            "La Bibliothèque nationale rassemble tous les livres publiés dans le pays et les conserve pour les lecteurs de demain. Les visiteurs peuvent consulter le catalogue sur les terminaux des salles de lecture et demander des documents conservés dans les magasins. De nombreux journaux anciens ont été numérisés et se lisent désormais à distance.",
        ),
        (
            "German",
            "Die Nationalbibliothek sammelt alle im Land erschienenen Bücher und bewahrt sie für künftige Leserinnen und Leser auf. Besucher können den Katalog an den Terminals der Lesesäle durchsuchen und Bestände aus dem Magazin bestellen. Viele alte Zeitschriften und Zeitungen wurden digitalisiert und lassen sich heute bequem von zu Hause über das Internet lesen.",
        ),
        (
            "Spanish",
            "La Biblioteca Nacional reúne todos los libros publicados en el país y los conserva para los lectores del futuro. Los visitantes pueden consultar el catálogo en las terminales de las salas de lectura y pedir materiales que se guardan en los depósitos. Muchas revistas y periódicos antiguos ya están digitalizados, así que se pueden leer desde casa por internet.",
        ),
    ];
    for (language, text) in samples {
        assert!(text.chars().count() >= 200, "{language}");
        assert!(!looks_garbled(text), "{language}");
    }
}

#[test]
fn text_over_200000_chars_is_judged_on_four_50000_char_samples() {
    let with_broken_at = |start: usize| {
        let mut chars = vec![' '; 400_000];
        chars[..1_000].fill('a');
        chars[start..start + 1_000].fill('\u{FFFD}');
        chars.into_iter().collect::<String>()
    };
    for (start, garbled) in [
        (49_000, true),
        (50_000, false),
        (99_000, false),
        (100_000, true),
        (349_000, true),
        (350_000, false),
    ] {
        assert_eq!(looks_garbled(&with_broken_at(start)), garbled, "{start}");
    }
}

#[test]
fn sampling_preserves_unicode_character_offsets_and_ignores_the_remainder() {
    let pattern = "a日🦀bλ".chars().cycle();
    for len in [0, 1, 200_000, 200_001, 400_007] {
        let text: String = pattern.clone().take(len).collect();
        let chars: Vec<_> = text.chars().collect();
        let expected = if len <= 200_000 {
            chars
        } else {
            chars
                .chunks_exact(len / 4)
                .flat_map(|part| &part[..50_000])
                .copied()
                .collect()
        };
        assert!(super::sample(&text).eq(expected), "{len}");
    }
}

#[test]
fn combined_signals_require_controls_script_changes_and_two_major_scripts() {
    let sample = |controls: usize, changes: usize, second: usize| {
        let mut text = format!(
            "{}{}{} ",
            "\u{3}".repeat(controls),
            "ྜホ ".repeat(changes),
            "ᅜ".repeat(second)
        );
        let counted = text.chars().filter(|c| !c.is_whitespace()).count();
        text.push_str(&"表".repeat(200 - counted));
        text
    };
    assert!(looks_garbled(&sample(8, 5, 6)));
    assert!(!looks_garbled(&sample(7, 5, 6)));
    assert!(!looks_garbled(&sample(8, 4, 6)));
    assert!(!looks_garbled(&sample(8, 5, 5)));
    assert!(!looks_garbled(
        &sample(8, 5, 6).replace('\u{3}', "\u{e000}")
    ));
}

#[test]
fn bilingual_tables_and_equations_do_not_need_a_pdf_warning() {
    for line in [
        "年度 | 研究成果 | 연구 결과 | 2025 | 1,234 | 56.78%\n",
        "測定値α = 2π × r² / 4  標準偏差 σ = 0.05  \u{e000}\n",
        "報告書 1. 集計結果 Table 2. Comparison of annual totals 2024–2025\n",
    ] {
        assert!(!looks_garbled(&line.repeat(12)), "{line}");
    }
}
