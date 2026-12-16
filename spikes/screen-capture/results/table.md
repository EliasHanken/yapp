| run | captured fps | encoder | encode ms/frame | Mbit/s | received fps | missing frames | delay p50 ms | p95 | p99 | decoder | decode ms/frame | sharer CPU % | watcher CPU % | WindowServer CPU % | replayd CPU % | sharer MB | watcher MB | GPU % (system) | to BGRA ms/frame | load avg |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| baseline-layers | – | – | – | – | – | – | – | – | – | – | – | 3.1 | – | 36.3 | 0.0 | 15 | – | 12 | – | 20.6/19.7 |
| sck-h264-30 | 29.3 | VideoToolbox | 4.8 | 1.26 | 29.5 | 25 | 36 | 50 | 63 | VideoToolbox | 2.5 | 6.7 | 2.5 | 44.3 | 1.4 | 29 | 18 | 14 | – | 21.1/27.3 |
| sck-h264-60-image | 56.7 | VideoToolbox | 4.5 | 1.96 | 55.8 | 132 | 32 | 42 | 267 | VideoToolbox | 2.6 | 8.7 | 10.9 | 46.9 | 2.6 | 26 | 100 | 16 | 1.70 | 23.0/19.2 |
| sck-h264-60-metal | 56.4 | VideoToolbox | 5.1 | 2.04 | 56.1 | 157 | 39 | 62 | 93 | VideoToolbox | 2.8 | 9.0 | 6.6 | 48.9 | 3.0 | 25 | 35 | 16 | – | 27.5/33.2 |
| sck-h264-60-surface | 56.4 | VideoToolbox | 4.5 | 1.92 | 56.0 | 160 | 32 | 42 | 58 | VideoToolbox | 2.1 | 9.2 | 3.9 | 47.2 | 2.8 | 25 | 72 | 16 | – | 32.3/24.7 |
| sck-h264-60 | 55.4 | VideoToolbox | 5.3 | 1.60 | 54.9 | 208 | 39 | 76 | 99 | VideoToolbox | 3.4 | 9.6 | 4.1 | 48.8 | 2.9 | 25 | 21 | 16 | – | 28.7/33.9 |
| sck-vp8-30 | 26.0 | libvpx | 10.5 | 1.49 | 23.5 | 249 | 14 | 142 | 655 | libvpx | 1.6 | 63.4 | 4.7 | 44.4 | 1.5 | 100 | 37 | 14 | – | 36.4/30.8 |
| sck-vp8-60-image | 46.5 | libvpx | 9.8 | 2.35 | 46.6 | 405 | 27 | 92 | 347 | libvpx | 4.4 | 106.8 | 12.0 | 43.7 | 2.4 | 102 | 126 | 16 | 4.04 | 21.5/24.3 |
| sck-vp8-60 | 49.3 | libvpx | 8.6 | 1.80 | 31.3 | 1143 | 26 | 34 | 473 | libvpx | 1.3 | 111.3 | 5.8 | 45.5 | 2.3 | 102 | 37 | 16 | – | 27.4/24.4 |
| sdk-h264-30 | 28.6 | VideoToolbox | 4.8 | 1.12 | 28.2 | 74 | 40 | 59 | 85 | VideoToolbox | 2.2 | 11.0 | 2.2 | 49.5 | 0.0 | 31 | 18 | 14 | – | 21.8/31.1 |
| sdk-h264-60 | 57.8 | VideoToolbox | 4.4 | 1.90 | 57.6 | 100 | 32 | 41 | 56 | VideoToolbox | 1.7 | 15.4 | 3.5 | 55.4 | 0.0 | 34 | 22 | 16 | – | 28.9/26.8 |
