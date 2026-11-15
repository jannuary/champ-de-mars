#!/bin/sh
set -u

GEOMETRY=$1
OUTPUT=$2
RECORDER=$3
RECORDS_DESKTOP_AUDIO=${4:-off}
RECORDS_MICROPHONE=${5:-off}
RECORDING_FRAMES_PER_SECOND=30
AUDIO_SAMPLE_RATE=48000
AUDIO_CHANNELS=2
VAAPI_DEVICE=${CHAMP_DE_MARS_VAAPI_DEVICE:-/dev/dri/renderD128}
WORK_DIRECTORY=$(mktemp -d "${XDG_RUNTIME_DIR:-/tmp}/champ-recording.XXXXXXXX") || exit 1
FRAME_PIPE="$WORK_DIRECTORY/frames"
mkfifo "$FRAME_PIPE" || exit 1

# Newer pw-record wraps what it writes to a pipe in a file header unless asked for bare samples.
RAW_SAMPLES_FLAG=
if pw-record --help 2>/dev/null | grep -q -- --raw; then
    RAW_SAMPLES_FLAG=--raw
fi

AUDIO_INPUTS=
AUDIO_TRACKS=
AUDIO_PIDS=
AUDIO_INPUT_NUMBER=1

# Each sound source becomes its own track, desktop audio first, as most players play only the first.
record_sound() {
    SOUND_PIPE="$WORK_DIRECTORY/$1"
    mkfifo "$SOUND_PIPE" || return
    pw-record --rate "$AUDIO_SAMPLE_RATE" --channels "$AUDIO_CHANNELS" --format s16 --latency 20ms --properties "$2" $RAW_SAMPLES_FLAG - > "$SOUND_PIPE" 2>/dev/null &
    AUDIO_PIDS="$AUDIO_PIDS $!"
    AUDIO_INPUTS="$AUDIO_INPUTS -use_wallclock_as_timestamps 1 -f s16le -ar $AUDIO_SAMPLE_RATE -ac $AUDIO_CHANNELS -i $SOUND_PIPE"
    AUDIO_TRACKS="$AUDIO_TRACKS -map $AUDIO_INPUT_NUMBER:a"
    AUDIO_INPUT_NUMBER=$((AUDIO_INPUT_NUMBER + 1))
}

# Without a reachable PipeWire a sound input would never deliver anything, so the recording stays silent.
if command -v pw-record >/dev/null 2>&1 && timeout 2 pw-cli info 0 >/dev/null 2>&1; then
    if [ "$RECORDS_DESKTOP_AUDIO" = on ]; then
        record_sound desktop-audio '{ stream.capture.sink=true node.name=champ-de-mars-recording }'
    fi
    if [ "$RECORDS_MICROPHONE" = on ]; then
        record_sound microphone '{ node.name=champ-de-mars-recording-microphone }'
    fi
fi

encode() {
    # shellcheck disable=SC2086
    ffmpeg -hide_banner -loglevel error "$@" -y "$OUTPUT" &
    ENCODER_PID=$!
}

VIDEO_INPUT="-use_wallclock_as_timestamps 1 -i $FRAME_PIPE"
EVEN_SIZE='pad=ceil(iw/2)*2:ceil(ih/2)*2'
case "$OUTPUT" in
*.webm)
    # shellcheck disable=SC2086
    encode $VIDEO_INPUT $AUDIO_INPUTS -map 0:v $AUDIO_TRACKS -vf "$EVEN_SIZE,format=yuv420p" -c:v libvpx-vp9 -deadline realtime -cpu-used 8 -row-mt 1 -b:v 0 -crf 32 -c:a libopus
    ;;
*)
    if ffmpeg -hide_banner -loglevel error -init_hw_device "vaapi=screen:$VAAPI_DEVICE" -filter_hw_device screen -f lavfi -i 'color=size=64x64:rate=1' -frames:v 1 -vf 'format=nv12,hwupload' -c:v h264_vaapi -f null - >/dev/null 2>&1; then
        # shellcheck disable=SC2086
        encode -init_hw_device "vaapi=screen:$VAAPI_DEVICE" -filter_hw_device screen $VIDEO_INPUT $AUDIO_INPUTS -map 0:v $AUDIO_TRACKS -vf "$EVEN_SIZE,format=nv12,hwupload" -c:v h264_vaapi -c:a aac
    else
        # shellcheck disable=SC2086
        encode $VIDEO_INPUT $AUDIO_INPUTS -map 0:v $AUDIO_TRACKS -vf "$EVEN_SIZE,format=yuv420p" -c:v libopenh264 -c:a aac
    fi
    ;;
esac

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
# The encoder finishes once every input has ended, so the sound stops with the picture.
for AUDIO_PID in $AUDIO_PIDS; do
    kill "$AUDIO_PID" 2>/dev/null || true
done
if [ "$CAPTURE_STATUS" -ne 0 ]; then
    kill "$ENCODER_PID" 2>/dev/null || true
fi
wait "$ENCODER_PID"
ENCODER_STATUS=$?
rm -f "$WORK_DIRECTORY"/*
rmdir "$WORK_DIRECTORY"
[ "$CAPTURE_STATUS" -eq 0 ] && [ "$ENCODER_STATUS" -eq 0 ]
