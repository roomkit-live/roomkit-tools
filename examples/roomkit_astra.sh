#!/bin/sh
# Run from the checkout so uv builds its native driver and sees the example modules.
set -eu
cd "$(dirname "$0")/.."
exec uv run --python 3.12 --no-project --isolated --with '.[roomkit]' \
  --with 'roomkit[openai,local-audio,webrtc-aec,sherpa-onnx]>=0.124' \
  --with 'roomkit-providers>=0.1.0,<0.2' --with 'huggingface-hub>=1,<3' --with pillow \
  python examples/roomkit_realtime_browser.py --provider astra --desktop --full-screen \
  --full-duplex "$@"
