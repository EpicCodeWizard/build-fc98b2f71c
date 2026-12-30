# Third-party code

| Code | License | Where |
| --- | --- | --- |
| libusb-win32 1.4.0.2 | driver GPL, library LGPL | `crates/setup/third_party`, not in the repo; the DLL is loaded at run time |
| FFmpeg n8.1.3 (libavcodec, libavutil) | LGPL-2.1+ | `crates/capture/third_party`, not in the repo; linked statically |
| libjpeg-turbo 3.2.1 | IJG, BSD-3, zlib | `crates/capture/third_party`, not in the repo; linked statically |
| playfair, from [UxPlay](https://github.com/FDH2/UxPlay) `lib/playfair` at 02fd126 (first published by EstebanKubata, then in RPiPlay) | GPL-3.0 | `crates/airplay/third_party/playfair`, unchanged, with its license; compiled in |
| UxPlay and RPiPlay `lib` (protocol steps, pairing, PIN; the four fixed replies in `playfair_tables.rs`) | LGPL-2.1+ files in a GPL-3.0 program | rewritten in Rust in `crates/airplay/src/protocol` |
| csrp, by way of UxPlay's `srp.c` (Apple's SRP variant) | MIT, (c) 2013 Tom Cocagne | rewritten in Rust in `crates/airplay/src/protocol/pin.rs` |
| alac 0.5 (crates.io) | MIT or Apache-2.0 | ALAC sound of a wireless phone |
| unicode-width 0.2, unicode-segmentation 1 (crates.io) | MIT or Apache-2.0 | how wide a letter is in the terminal, and where one ends |

The absolute pointer's report layout and the 2 s wake-up behaviour were checked against
[esp32-iphone-agent](https://github.com/jinwon-int/esp32-iphone-agent) and
[Mac_iPhone_touch](https://github.com/Heresyouyou/Mac_iPhone_touch) (both MIT). No code was copied.

playfair undoes FairPlay's wrapping of the AirPlay session key and was reverse engineered; Apple licenses
no such code. Section 13 of the GPL-3.0 allows combining it with this AGPL-3.0 program; its own files stay
GPL-3.0. The wireless sound (AAC-ELD) is decoded by FFmpeg's own decoder. FDK-AAC is left out on purpose:
its license is considered incompatible with the GPL.

How a phone is recognised and kept awake over Wi-Fi (`crates/airplay/src/lockdown.rs`) was learned from
[pymobiledevice3](https://github.com/doronz88/pymobiledevice3) (GPL-3.0), [netmuxd](https://github.com/jkcoxson/netmuxd)
(LGPL-2.1) and [idevice](https://github.com/jkcoxson/idevice) (MIT). No code was copied.
