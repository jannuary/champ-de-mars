#!/bin/sh
set -u

GEOMETRY=$1
OUTPUT=$2
RECORDER=$3
RECORDING_FRAMES_PER_SECOND=30
VAAPI_DEVICE=${CHAMP_DE_MARS_VAAPI_DEVICE:-/dev/dri/renderD128}
WORK_DIRECTORY=$(mktemp -d "${XDG_RUNTIME_DIR:-/tmp}/champ-recording.XXXXXXXX") || exit 1
FRAME_PIPE="$WORK_DIRECTORY/frames"
mkfifo "$FRAME_PIPE" || exit 1

if ffmpeg -hide_banner -loglevel error -init_hw_device "vaapi=screen:$VAAPI_DEVICE" -filter_hw_device screen -f lavfi -i 'color=size=64x64:rate=1' -frames:v 1 -vf 'format=nv12,hwupload' -c:v h264_vaapi -f null - >/dev/null 2>&1; then
    ffmpeg -hide_banner -loglevel error -init_hw_device "vaapi=screen:$VAAPI_DEVICE" -filter_hw_device screen -i "$FRAME_PIPE" -vf 'pad=ceil(iw/2)*2:ceil(ih/2)*2,format=nv12,hwupload' -c:v h264_vaapi -y "$OUTPUT" &
else
    ffmpeg -hide_banner -loglevel error -i "$FRAME_PIPE" -vf 'pad=ceil(iw/2)*2:ceil(ih/2)*2,format=yuv420p' -c:v libopenh264 -y "$OUTPUT" &
fi
ENCODER_PID=$!
"$RECORDER" --overwrite --no-dmabuf --no-damage --framerate "$RECORDING_FRAMES_PER_SECOND" --geometry "$GEOMETRY" --codec rawvideo --pixel-format bgr0 --muxer nut --file "$FRAME_PIPE" &
CAPTURE_PID=$!

stop_capture() {
    kill -INT "$CAPTURE_PID" 2>/dev/null || true
}
trap stop_capture INT TERM
wait "$CAPTURE_PID"
CAPTURE_STATUS=$?
if [ "$CAPTURE_STATUS" -gt 128 ]; then
    wait "$CAPTURE_PID"
    CAPTURE_STATUS=$?
fi
if [ "$CAPTURE_STATUS" -ne 0 ]; then
    kill "$ENCODER_PID" 2>/dev/null || true
fi
wait "$ENCODER_PID"
ENCODER_STATUS=$?
rm -f "$FRAME_PIPE"
rmdir "$WORK_DIRECTORY"
[ "$CAPTURE_STATUS" -eq 0 ] && [ "$ENCODER_STATUS" -eq 0 ]
