#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};

/// Yalnızca *Ayarlar → Açık Kaynak Lisansları* ekranında yasal atıf amacıyla gösterilir.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenSourceLicense {
    pub name: String,
    pub license: String,
    pub url: String,
    pub summary: String,
}

pub fn open_source_licenses() -> Vec<OpenSourceLicense> {
    vec![
        OpenSourceLicense {
            name: "Tauri".to_owned(),
            license: "MIT / Apache-2.0".to_owned(),
            url: "https://tauri.app".to_owned(),
            summary: "Masaüstü uygulama çatısı ve sistem eklentileri.".to_owned(),
        },
        OpenSourceLicense {
            name: "React".to_owned(),
            license: "MIT".to_owned(),
            url: "https://react.dev".to_owned(),
            summary: "Kullanıcı arayüzü bileşen kütüphanesi.".to_owned(),
        },
        OpenSourceLicense {
            name: "Tailwind CSS".to_owned(),
            license: "MIT".to_owned(),
            url: "https://tailwindcss.com".to_owned(),
            summary: "Arayüz stil sistemi.".to_owned(),
        },
        OpenSourceLicense {
            name: "Lucide".to_owned(),
            license: "ISC".to_owned(),
            url: "https://lucide.dev".to_owned(),
            summary: "Tek çizgi kalınlıklı vektör ikon seti.".to_owned(),
        },
        OpenSourceLicense {
            name: "yt-dlp".to_owned(),
            license: "The Unlicense".to_owned(),
            url: "https://github.com/yt-dlp/yt-dlp".to_owned(),
            summary: "Harici medya indirme bileşeni (ilk açılışta indirilir).".to_owned(),
        },
        OpenSourceLicense {
            name: "N_m3u8DL-RE".to_owned(),
            license: "MIT".to_owned(),
            url: "https://github.com/nilaoda/N_m3u8DL-RE".to_owned(),
            summary: "Harici akış indirme bileşeni (ilk açılışta indirilir).".to_owned(),
        },
        OpenSourceLicense {
            name: "FFmpeg".to_owned(),
            license: "GPL-3.0 / LGPL-2.1+".to_owned(),
            url: "https://ffmpeg.org".to_owned(),
            summary: "Harici medya dönüştürme ve doğrulama bileşeni (ilk açılışta indirilir)."
                .to_owned(),
        },
        OpenSourceLicense {
            name: "Deno".to_owned(),
            license: "MIT".to_owned(),
            url: "https://deno.com".to_owned(),
            summary: "Harici betik çalışma ortamı (ilk açılışta indirilir).".to_owned(),
        },
        OpenSourceLicense {
            name: "SQLite / rusqlite".to_owned(),
            license: "Public Domain / MIT".to_owned(),
            url: "https://www.sqlite.org".to_owned(),
            summary: "Yerel ayarlar ve indirme geçmişi veritabanı.".to_owned(),
        },
    ]
}
