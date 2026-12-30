#!/bin/sh
# Launch the native Rust calculator on Linux, macOS, and other POSIX systems.
# Missing processed maps are downloaded from the official maps-v1.9.0.1 release.
# Download behavior follows curl's documented --fail/--location semantics:
# https://curl.se/docs/manpage.html

set -eu

ROOT_DIR=$(CDPATH= cd -P "$(dirname "$0")" && pwd) || {
    printf '%s\n' 'PR Mortar Calculator cannot determine its repository directory.' >&2
    exit 1
}
MAPS_DIR=$ROOT_DIR/packed_maps
MAP_PACK_URL=https://github.com/zadzanl/Project-Reality-Mortar-Calculator/releases/download/maps-v1.9.0.1/pr-maps-pack.zip
WORK_DIR=

cleanup() {
    if [ -n "${WORK_DIR:-}" ]; then
        rm -rf "$WORK_DIR"
    fi
}
trap cleanup EXIT

maps_ready() {
    [ -f "$MAPS_DIR/manifest.json" ] || return 1

    for map_file in "$MAPS_DIR"/*.prmap; do
        if [ -f "$map_file" ]; then
            return 0
        fi
    done

    return 1
}

fail_map_pack() {
    printf '\n%s\n' 'PR Mortar Calculator cannot start: processed map data is unavailable.' >&2
    printf '%s\n' "Expected a valid manifest and .prmap files in: $MAPS_DIR" >&2
    printf '%s\n' 'Check your internet connection or download pr-maps-pack.zip from the' >&2
    printf '%s\n' 'maps-v1.9.0.1 release and extract its packed_maps folder here.' >&2
    exit 1
}

if ! command -v cargo >/dev/null 2>&1; then
    printf '%s\n' 'Rust Cargo was not found on PATH.' >&2
    printf '%s\n' 'Install Rust, reopen this terminal, and run this launcher again.' >&2
    exit 1
fi

if ! maps_ready; then
    if ! command -v mktemp >/dev/null 2>&1 || ! command -v unzip >/dev/null 2>&1; then
        printf '%s\n' 'PR Mortar Calculator needs both mktemp and unzip to download map data.' >&2
        fail_map_pack
    fi

    downloader=
    if command -v curl >/dev/null 2>&1; then
        downloader=curl
    elif command -v wget >/dev/null 2>&1; then
        downloader=wget
    else
        printf '%s\n' 'No supported downloader found. Install curl or wget and try again.' >&2
        fail_map_pack
    fi

    printf '%s\n' 'Processed map data is missing. Downloading the official map pack...'
    # Keep the staging directory beside packed_maps so the final rename stays
    # on one filesystem and cannot expose a half-copied map pack.
    WORK_DIR=$(mktemp -d "$ROOT_DIR/.pr-mortar.XXXXXX") || fail_map_pack
    archive=$WORK_DIR/pr-maps-pack.zip
    extract_dir=$WORK_DIR/extracted
    staged_dir=$WORK_DIR/packed_maps
    mkdir "$extract_dir" "$staged_dir"

    if [ "$downloader" = curl ]; then
        if ! curl -fL --retry 3 --output "$archive" "$MAP_PACK_URL"; then
            fail_map_pack
        fi
    else
        if ! wget -O "$archive" "$MAP_PACK_URL"; then
            fail_map_pack
        fi
    fi

    if ! unzip -tq "$archive" >/dev/null; then
        printf '%s\n' 'The downloaded map pack is not a valid ZIP archive.' >&2
        fail_map_pack
    fi
    if ! unzip -q "$archive" -d "$extract_dir"; then
        fail_map_pack
    fi

    source_dir=$extract_dir/packed_maps
    manifest=$source_dir/manifest.json
    map_file=
    if [ -d "$source_dir" ]; then
        for candidate in "$source_dir"/*.prmap; do
            if [ -f "$candidate" ]; then
                map_file=$candidate
                break
            fi
        done
    fi
    if [ ! -f "$manifest" ] || [ -z "$map_file" ]; then
        printf '%s\n' 'The downloaded map pack did not contain manifest.json and .prmap files.' >&2
        fail_map_pack
    fi

    cp -p "$manifest" "$staged_dir/manifest.json"
    for map_file in "$source_dir"/*.prmap; do
        if [ -f "$map_file" ]; then
            cp -p "$map_file" "$staged_dir/"
        fi
    done
    # Keep optional building-height and road-class sidecars when the release contains them.
    for dsm_file in "$source_dir"/*.prdsm; do
        if [ -f "$dsm_file" ]; then
            cp -p "$dsm_file" "$staged_dir/"
        fi
    done
    for road_file in "$source_dir"/*.prroad; do
        if [ -f "$road_file" ]; then
            cp -p "$road_file" "$staged_dir/"
        fi
    done

    backup_dir=$ROOT_DIR/.packed_maps.previous.$$
    if [ -e "$MAPS_DIR" ] || [ -L "$MAPS_DIR" ]; then
        if [ -e "$backup_dir" ] || [ -L "$backup_dir" ]; then
            printf '%s\n' "Cannot create a safe map backup path: $backup_dir" >&2
            fail_map_pack
        fi
        if ! mv "$MAPS_DIR" "$backup_dir"; then
            fail_map_pack
        fi
    fi
    if mv "$staged_dir" "$MAPS_DIR"; then
        rm -rf "$backup_dir"
    else
        if [ -e "$backup_dir" ] || [ -L "$backup_dir" ]; then
            mv "$backup_dir" "$MAPS_DIR"
        fi
        fail_map_pack
    fi
fi

if ! maps_ready; then
    fail_map_pack
fi

printf '%s\n' 'Starting PR Mortar Calculator...'
if [ -n "$WORK_DIR" ]; then
    rm -rf "$WORK_DIR"
fi
WORK_DIR=
trap - EXIT
cd "$ROOT_DIR"
exec cargo run --release --locked -p pr-app --bin pr-mortar -- --maps "$MAPS_DIR"
