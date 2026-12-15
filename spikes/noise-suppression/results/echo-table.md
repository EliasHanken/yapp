| chain | removed, far end alone (dB) | noise removed (dB) | near end alone PESQ / STOI | double talk PESQ / STOI |
|---|---|---|---|---|
| mic (unprocessed) | 0.0 | 0.0 | 1.27 / 0.896 | 1.21 / 0.871 |
| WebRTC NS alone (no AEC) | 3.3 | 11.9 | 1.81 / 0.888 | 1.40 / 0.852 |
| DFN3 alone (no AEC) | 4.0 | 47.9 | 2.93 / 0.946 | 1.87 / 0.909 |
| AEC | 7.9 | 0.3 | 1.27 / 0.895 | 1.15 / 0.769 |
| AEC -> RNNoise | 11.8 | 43.7 | 1.56 / 0.908 | 1.26 / 0.791 |
| AEC -> DFN3 24 dB | 25.9 | 24.1 | 2.54 / 0.924 | 1.38 / 0.798 |
| AEC -> DFN3 | 32.0 | 50.5 | 2.70 / 0.933 | 1.45 / 0.802 |
