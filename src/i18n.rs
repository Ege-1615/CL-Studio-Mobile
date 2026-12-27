//! The interface languages (Honeydew change): English, Vietnamese, Japanese and Russian, and WL Studio's Turkish and
//! Spanish, which cover more of the app ([`TR_ES`]). [`tr`] gives the current
//! language's text for an English label, and the label itself where [`TABLE`] has none, so a label not translated yet
//! shows in English. Labels keep their English text as identity (ids, tests, stored values): only drawing translates.

use std::sync::atomic::{AtomicU8, Ordering};

/// The languages by the stored id, each in its own words.
pub const LANGUAGES: [&str; 6] = [
    "English",
    "Tiếng Việt",
    "日本語",
    "Русский",
    "Türkçe",
    "Español",
];

static CURRENT: AtomicU8 = AtomicU8::new(0);

/// Shows the interface in language `id` ([`LANGUAGES`]); an unknown one is English.
/// Returns whether that changed it.
pub fn set(id: u8) -> bool {
    let known = usize::from(id) < LANGUAGES.len();
    let id = if known { id } else { 0 };
    CURRENT.swap(id, Ordering::Relaxed) != id
}

/// Japanese, in [`LANGUAGES`].
pub const JAPANESE: u8 = 2;

/// `label` in the current language.
pub fn tr(label: &str) -> &str {
    lookup(label, CURRENT.load(Ordering::Relaxed))
}

fn lookup(label: &str, language: u8) -> &str {
    match language {
        0 => label,
        4 | 5 => (latin().labels.get(label)).map_or(label, |row| row[usize::from(language) - 4]),
        _ => match TABLE.binary_search_by(|row| row.0.cmp(label)) {
            Ok(at) => TABLE[at].1[usize::from(language) - 1],
            Err(_) => label,
        },
    }
}

/// `line` of a message in the current language: a label, or one of [`TR_ES`]'s with `{}` where a number or a name goes.
pub fn tr_line(line: &str) -> std::borrow::Cow<'_, str> {
    line_in(line, CURRENT.load(Ordering::Relaxed))
}

fn line_in(line: &str, language: u8) -> std::borrow::Cow<'_, str> {
    let whole = lookup(line, language);
    if whole != line || !matches!(language, 4 | 5) {
        return whole.into();
    }
    for (pattern, row) in &latin().patterns {
        let Some(filled) = fill(line, pattern, row[usize::from(language) - 4]) else {
            continue;
        };
        return filled.into();
    }
    line.into()
}

/// `line` as `pattern` reads it, its `{}` parts put into `translation`; `None` when it does not match.
fn fill(line: &str, pattern: &str, translation: &str) -> Option<String> {
    let mut fixed = pattern.split("{}");
    let mut rest = line.strip_prefix(fixed.next()?)?;
    let mut parts = Vec::new();
    let mut fixed = fixed.peekable();
    while let Some(next) = fixed.next() {
        // The last piece ends the line.
        let at = match fixed.peek() {
            None => rest
                .len()
                .checked_sub(next.len())
                .filter(|&at| rest.is_char_boundary(at))?,
            Some(_) => rest.find(next)?,
        };
        let (part, after) = rest.split_at(at);
        parts.push(part);
        rest = after.strip_prefix(next)?;
    }
    let mut out = String::new();
    let mut pieces = translation.split("{}");
    out.push_str(pieces.next()?);
    for (part, piece) in parts.iter().zip(pieces) {
        out.push_str(part);
        out.push_str(piece);
    }
    Some(out)
}

/// Turkish and Spanish: a line each, `English|Türkçe|Español`.
const TR_ES: &str = include_str!("i18n/tr_es.txt");

/// [`TR_ES`] as looked up: the labels, and the lines with a `{}`.
struct Latin {
    labels: std::collections::HashMap<&'static str, [&'static str; 2]>,
    patterns: Vec<(&'static str, [&'static str; 2])>,
}

fn latin() -> &'static Latin {
    static LATIN: std::sync::OnceLock<Latin> = std::sync::OnceLock::new();
    LATIN.get_or_init(|| {
        let rows = TR_ES.lines().filter_map(|line| {
            let mut cells = line.split('|');
            Some((cells.next()?, [cells.next()?, cells.next()?]))
        });
        let (patterns, labels): (Vec<_>, Vec<_>) =
            rows.partition(|(label, _)| label.contains("{}"));
        Latin {
            labels: labels.into_iter().collect(),
            patterns,
        }
    })
}

/// English, then Vietnamese, Japanese and Russian; sorted by the English.
#[rustfmt::skip]
const TABLE: &[(&str, [&str; 3])] = &[
    ("Advanced:", ["Nâng cao:", "詳細:", "Дополнительно:"]),
    ("Animation:", ["Hiệu ứng động:", "アニメーション:", "Анимация:"]),
    ("Application:", ["Ứng dụng:", "アプリケーション:", "Приложение:"]),
    ("Audio buffer size", ["Kích thước bộ đệm âm thanh", "オーディオバッファサイズ", "Размер аудиобуфера"]),
    ("Audio input:", ["Ngõ vào âm thanh:", "オーディオ入力:", "Аудиовход:"]),
    ("Audio:", ["Âm thanh:", "オーディオ:", "Аудио:"]),
    ("Authentication token", ["Mã xác thực", "認証トークン", "Токен авторизации"]),
    ("Auto", ["Tự động", "自動", "Авто"]),
    ("Back", ["Lùi", "戻る", "Назад"]),
    ("CONTROL", ["ĐIỀU KHIỂN", "コントロール", "КОНТРОЛЬ"]),
    ("Cancel", ["Hủy", "キャンセル", "Отмена"]),
    ("Close", ["Đóng", "閉じる", "Закрыть"]),
    ("Cloud backup:", ["Sao lưu đám mây:", "クラウドバックアップ:", "Облачная копия:"]),
    ("Continuous scrolling during playback", ["Cuộn liên tục khi phát", "再生中の連続スクロール", "Плавная прокрутка при воспроизведении"]),
    ("Copy", ["Sao chép", "コピー", "Копировать"]),
    ("Cut", ["Cắt", "切り取り", "Вырезать"]),
    ("Delete", ["Xóa", "削除", "Удалить"]),
    ("Done", ["Xong", "完了", "Готово"]),
    ("Download Plugin:", ["Tải plugin:", "プラグインを追加:", "Загрузка плагина:"]),
    ("Duplicate", ["Nhân đôi", "複製", "Дублировать"]),
    ("Edit", ["Sửa", "編集", "Правка"]),
    ("Enable MCP control", ["Bật điều khiển MCP", "MCP制御を有効化", "Управление через MCP"]),
    ("Enable audio recording latency compensation", ["Bù độ trễ khi thu âm", "録音レイテンシー補正", "Компенсация задержки записи"]),
    ("Enable background audio (iOS Only)", ["Bật âm thanh nền (chỉ iOS)", "バックグラウンド再生 (iOSのみ)", "Фоновое аудио (только iOS)"]),
    ("Enable count-in when recording", ["Đếm nhịp trước khi thu", "録音時のカウントイン", "Отсчёт перед записью"]),
    ("Enable multitrack recording", ["Bật thu âm đa rãnh", "マルチトラック録音", "Многодорожечная запись"]),
    ("Enable sharing files with nearby devices", ["Chia sẻ tệp với thiết bị ở gần", "近くの機器とファイル共有", "Обмен файлами с устройствами рядом"]),
    ("Export", ["Xuất", "エクスポート", "Экспорт"]),
    ("Full", ["Đầy đủ", "フル", "Полная"]),
    ("Help", ["Trợ giúp", "ヘルプ", "Справка"]),
    ("Import", ["Nhập", "読込", "Импорт"]),
    ("Import folder", ["Nhập thư mục", "フォルダーをインポート", "Импорт папки"]),
    ("Input device:", ["Thiết bị vào:", "入力デバイス:", "Устройство ввода:"]),
    ("Input gain", ["Khuếch đại ngõ vào", "入力ゲイン", "Усиление входа"]),
    ("Install", ["Cài đặt", "インストール", "Установить"]),
    ("Install sound library…", ["Cài thư viện âm thanh…", "サウンドライブラリを導入…", "Установить библиотеку звуков…"]),
    ("Keyboard in pickers", ["Bàn phím trong bảng chọn", "選択画面に鍵盤を表示", "Клавиатура в окнах выбора"]),
    ("Landscape", ["Ngang", "横", "Альбомная"]),
    ("Language:", ["Ngôn ngữ:", "言語:", "Язык:"]),
    ("MIDI driver:", ["Trình điều khiển MIDI:", "MIDIドライバー:", "Драйвер MIDI:"]),
    ("MIDI:", ["MIDI:", "MIDI:", "MIDI:"]),
    ("Metronome level", ["Âm lượng máy đếm nhịp", "メトロノーム音量", "Громкость метронома"]),
    ("Metronome when recording", ["Máy đếm nhịp khi thu", "録音時のメトロノーム", "Метроном при записи"]),
    ("Minimal", ["Tối thiểu", "最小", "Минимальная"]),
    ("Multi core processing", ["Xử lý đa nhân", "マルチコア処理", "Многоядерная обработка"]),
    ("Mute", ["Tắt tiếng", "ミュート", "Без звука"]),
    ("New", ["Mới", "新規", "Новый"]),
    ("No", ["Không", "いいえ", "Нет"]),
    ("OK", ["OK", "OK", "OK"]),
    ("Open", ["Mở", "開く", "Открыть"]),
    ("Open folder", ["Mở thư mục", "フォルダーを開く", "Открыть папку"]),
    ("Original content folder", ["Thư mục nội dung gốc", "オリジナルコンテンツのフォルダー", "Папка исходного контента"]),
    ("Original content:", ["Nội dung gốc:", "オリジナルコンテンツ:", "Исходный контент:"]),
    ("PROJECT", ["DỰ ÁN", "プロジェクト", "ПРОЕКТ"]),
    ("Paste", ["Dán", "貼り付け", "Вставить"]),
    ("Play notes that started earlier", ["Phát nốt đã bắt đầu trước đó", "途中のノートも再生", "Играть ранее начатые ноты"]),
    ("Port", ["Cổng", "ポート", "Порт"]),
    ("Portrait", ["Dọc", "縦", "Портретная"]),
    ("Project version size limit:", ["Giới hạn dung lượng phiên bản:", "バージョン履歴の容量上限:", "Лимит размера версий:"]),
    ("Quantize", ["Lượng tử hóa", "クオンタイズ", "Квантование"]),
    ("REC", ["THU", "録音", "ЗАП"]),
    ("REWIND", ["TUA LẠI", "先頭へ", "В НАЧАЛО"]),
    ("Recording:", ["Thu âm:", "録音:", "Запись:"]),
    ("Redo", ["Làm lại", "やり直す", "Повторить"]),
    ("Reduced", ["Giảm bớt", "控えめ", "Сокращённая"]),
    ("Rename", ["Đổi tên", "名前を変更", "Переименовать"]),
    ("Reset", ["Đặt lại", "リセット", "Сброс"]),
    ("Restore default settings", ["Khôi phục cài đặt mặc định", "初期設定に戻す", "Сбросить настройки"]),
    ("Restore demo songs", ["Khôi phục bài hát mẫu", "デモ曲を復元", "Восстановить демо-песни"]),
    ("SETTINGS", ["CÀI ĐẶT", "設定", "НАСТРОЙКИ"]),
    ("SONGS", ["BÀI HÁT", "曲", "ПЕСНИ"]),
    ("Sample memory limit:", ["Giới hạn bộ nhớ mẫu:", "サンプルメモリ上限:", "Лимит памяти сэмплов:"]),
    ("Save", ["Lưu", "保存", "Сохранить"]),
    ("Scale is currently limited to", ["Tỷ lệ hiện giới hạn ở", "現在の倍率上限", "Масштаб сейчас ограничен"]),
    ("Scaling:", ["Tỷ lệ:", "表示倍率:", "Масштаб:"]),
    ("Scan Bluetooth MIDI Devices", ["Quét thiết bị MIDI Bluetooth", "Bluetooth MIDI機器を検索", "Поиск MIDI-устройств Bluetooth"]),
    ("Screen orientation:", ["Hướng màn hình:", "画面の向き:", "Ориентация экрана:"]),
    ("Search", ["Tìm", "検索", "Поиск"]),
    ("Select", ["Chọn", "選択", "Выбрать"]),
    ("Select all", ["Chọn tất cả", "すべて選択", "Выбрать всё"]),
    ("Set middle C to C4", ["Đặt C giữa là C4", "中央のCをC4にする", "Средняя C как C4"]),
    ("Share logs", ["Chia sẻ nhật ký", "ログを共有", "Поделиться журналами"]),
    ("Show CPU and RAM meters", ["Hiện mức CPU và RAM", "CPUとRAMのメーターを表示", "Индикаторы ЦП и ОЗУ"]),
    ("Show hidden tracks", ["Hiện rãnh ẩn", "非表示トラックを表示", "Показывать скрытые дорожки"]),
    ("Show key names on keyboard and piano roll", ["Hiện tên phím trên bàn phím và piano roll", "鍵盤とピアノロールに音名を表示", "Названия клавиш на клавиатуре и в пиано-ролле"]),
    ("Show notes of other clips", ["Bật nốt mờ", "ゴーストノート", "Призрачные ноты"]),
    ("Show performance overlay", ["Hiện lớp phủ hiệu năng", "パフォーマンス表示", "Показывать производительность"]),
    ("Show range labels on keyboard", ["Hiện nhãn quãng trên bàn phím", "鍵盤に音域を表示", "Метки диапазона на клавиатуре"]),
    ("Show value while dragging", ["Hiện giá trị khi kéo", "ドラッグ中に値を表示", "Показывать значение при перетаскивании"]),
    ("Smooth sound (heavy projects)", ["Âm thanh mượt (dự án nặng)", "音切れ防止 (重いプロジェクト)", "Плавный звук (тяжёлые проекты)"]),
    ("Solo", ["Solo", "ソロ", "Соло"]),
    ("Songs", ["Bài hát", "曲", "Песни"]),
    ("Sort", ["Sắp xếp", "並替", "Сортир."]),
    ("Sound credits", ["Nguồn âm thanh", "サウンドクレジット", "Авторы звуков"]),
    ("Sound library", ["Thư viện âm thanh", "サウンドライブラリ", "Библиотека звуков"]),
    ("Sound mode:", ["Chế độ âm thanh:", "サウンドモード:", "Режим звука:"]),
    ("Split", ["Tách", "分割", "Разделить"]),
    ("Status", ["Trạng thái", "状態", "Состояние"]),
    ("Sync automatically", ["Tự động đồng bộ", "自動同期", "Автосинхронизация"]),
    ("Sync only when connected to WiFi", ["Chỉ đồng bộ khi có WiFi", "WiFi接続時のみ同期", "Синхронизация только по WiFi"]),
    ("THEME CREATOR", ["TẠO GIAO DIỆN", "テーマ作成", "РЕДАКТОР ТЕМ"]),
    ("Theme creator", ["Trình tạo chủ đề", "テーマ作成", "Редактор тем"]),
    ("Theme:", ["Chủ đề:", "テーマ:", "Тема:"]),
    ("Time stretch...", ["Kéo giãn thời gian...", "タイムストレッチ...", "Растяжение времени..."]),
    ("UPDATES", ["CẬP NHẬT", "アップデート", "ОБНОВЛЕНИЯ"]),
    ("Undo", ["Hoàn tác", "元に戻す", "Отменить"]),
    ("User folder", ["Thư mục người dùng", "ユーザーフォルダー", "Папка пользователя"]),
    ("User folder:", ["Thư mục người dùng:", "ユーザーフォルダー:", "Папка пользователя:"]),
    ("User interface:", ["Giao diện người dùng:", "ユーザーインターフェース:", "Интерфейс:"]),
    ("Yes", ["Có", "はい", "Да"]),
    ("You are not signed in", ["Bạn chưa đăng nhập", "サインインしていません", "Вход не выполнен"]),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_translate_and_unknown_ones_stay_english() {
        assert!(
            TABLE.windows(2).all(|w| w[0].0 < w[1].0),
            "sorted, no twice"
        );
        assert_eq!(lookup("SETTINGS", 0), "SETTINGS");
        assert_eq!(lookup("SETTINGS", 1), "CÀI ĐẶT");
        assert_eq!(lookup("SETTINGS", 2), "設定");
        assert_eq!(lookup("SETTINGS", 3), "НАСТРОЙКИ");
        assert_eq!(lookup("My own channel", 3), "My own channel");
        assert_eq!(lookup("SETTINGS", 4), "AYARLAR");
        assert_eq!(lookup("SETTINGS", 5), "AJUSTES");
        assert_eq!(lookup("My own channel", 4), "My own channel");
    }

    /// Every label the other languages have, Turkish and Spanish have, once, with the same `{}` parts.
    #[test]
    fn turkish_and_spanish_cover_the_table() {
        let rows: Vec<Vec<&str>> = (TR_ES.lines()).map(|l| l.split('|').collect()).collect();
        assert!(
            rows.iter()
                .all(|r| r.len() == 3 && r.iter().all(|c| !c.is_empty()))
        );
        let parts = |s: &str| s.matches("{}").count();
        assert!(
            rows.iter()
                .all(|r| parts(r[0]) == parts(r[1]) && parts(r[0]) == parts(r[2]))
        );
        assert_eq!(latin().labels.len() + latin().patterns.len(), rows.len());
        for (label, _) in TABLE {
            let same = ["MIDI:"].contains(label);
            assert!(same || latin().labels.contains_key(label), "{label}");
        }
    }

    #[test]
    fn a_message_line_keeps_its_numbers_and_names() {
        assert_eq!(line_in("Delete the 3 clips?", 4), "3 klip silinsin mi?");
        assert_eq!(
            line_in("This leaves \"Bas ğ\", 2 lanes empty.", 4),
            "Bundan sonra \"Bas ğ\", 2 lanes boş kalır."
        );
        assert_eq!(
            line_in("Unpacked 3 files into \"Plugins/X\"", 5),
            "3 files extraídos en \"Plugins/X\""
        );
        assert_eq!(line_in("Something else", 4), "Something else");
        assert_eq!(line_in("Delete the 3 clips?", 0), "Delete the 3 clips?");
    }
}
