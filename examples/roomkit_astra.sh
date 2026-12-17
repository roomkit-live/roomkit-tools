#!/bin/sh
# Run from the checkout so uv builds its native driver and sees the example modules.
set -eu
cd "$(dirname "$0")/.."
# Until the new SDKs are released, run the sibling checkouts when available.
sdk_revision=679720ecafb4b360baa7dd553cff4cb857722f2a
providers_revision=ffc38dbf32639a46590991d339852229bcc1d77c
repo=https://github.com/roomkit-live
extras='[openai,local-audio,webrtc-aec,sherpa-onnx]'
sdk="roomkit$extras @ git+$repo/roomkit.git@$sdk_revision"
install=--with
providers="roomkit-providers @ git+$repo/roomkit-providers.git@$providers_revision"
if [ -f ../roomkit/src/roomkit/observations.py ]; then
  sdk="../roomkit$extras"
  install=--with-editable
fi
if [ -f ../roomkit-providers/crates/roomkit-providers-apple-vision/src/lib.rs ]; then
  providers=../roomkit-providers
fi
exec uv run --python 3.12 --no-project --isolated --with '.[roomkit]' \
  "$install" "$sdk" \
  --with "$providers" --with 'huggingface-hub>=1,<3' --with pillow \
  python examples/roomkit_realtime_browser.py --provider astra --desktop --full-screen \
  --full-duplex "$@"
