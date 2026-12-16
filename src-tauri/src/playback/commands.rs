// Copyright 2026 Atemukesu
// SPDX-License-Identifier: GPL-3.0-only

//! Tauri transport commands for the desktop playback engine.
//!
//! The frontend is a thin mirror: it loads a track, skips/pauses/seeks, and
//! receives state on the `audio:state` / `audio:ended` / `audio:error` events.

use tauri::State;

use crate::core::error::AppError;
use crate::playback::effects::EffectsSettings;
use crate::playback::engine::{
    device_info, enumerate_devices, AudioState, Command, DeviceInfo, Engine,
};
use crate::playback::graphic_eq::EqualizerState;
use crate::playback::limiter::LimiterSettings;

/// Load a track with an explicit initial playback intent. Building the byte
/// source happens on the worker, so this returns as soon as the command is
/// queued.
#[tauri::command]
pub fn audio_load(
    engine: State<Engine>,
    source_id: String,
    path: String,
    autoplay: Option<bool>,
) -> Result<(), AppError> {
    log::info!(
        "playback: audio_load queued source_id={source_id} path={path} autoplay={}",
        autoplay.unwrap_or(false)
    );
    engine.send(Command::Load {
        source_id,
        path,
        autoplay: autoplay.unwrap_or(false),
    })
}

/// Resume playback.
#[tauri::command]
pub fn audio_play(engine: State<Engine>) -> Result<(), AppError> {
    engine.send(Command::Play)
}

/// Pause playback.
#[tauri::command]
pub fn audio_pause(engine: State<Engine>) -> Result<(), AppError> {
    engine.send(Command::Pause)
}

/// Seek to an absolute position (seconds).
#[tauri::command]
pub fn audio_seek(
    context: State<crate::playback::context::PlaybackContext>,
    position_secs: f64,
) -> Result<(), AppError> {
    log::debug!("playback: audio_seek received {position_secs:.3}s");
    context.seek(position_secs);
    Ok(())
}

/// Set the output volume from a percentage (0-100).
#[tauri::command]
pub fn audio_set_volume(engine: State<Engine>, volume: f64) {
    engine.shared().set_volume_percent(volume);
}

/// Mute or unmute the output without losing the volume level.
#[tauri::command]
pub fn audio_set_mute(engine: State<Engine>, muted: bool) {
    engine.shared().set_muted(muted);
}

/// Set the playback-rate multiplier (1.0 = unchanged). Pitch is preserved by
/// the engine's time-stretcher.
#[tauri::command]
pub fn audio_set_speed(engine: State<Engine>, rate: f64) -> Result<(), AppError> {
    engine.send(Command::SetTempo { rate: rate as f32 })
}

/// Probe the output device for the sample rates it supports.
#[tauri::command]
pub fn audio_device_info(engine: State<Engine>) -> DeviceInfo {
    let shared = engine.shared();
    let mut info = device_info();
    info.current_rate = shared.device_rate();
    info
}

/// List the output devices currently available, with the music rates each one
/// supports. The first entry is the system default where distinguishable.
#[tauri::command]
pub fn audio_devices() -> Vec<crate::playback::engine::DeviceEntry> {
    enumerate_devices()
}

/// Select a specific output device. `device_id` of `null` (or `None`) follows
/// the system default. The worker reopens the stream and keeps the track.
#[tauri::command]
pub fn audio_set_device(engine: State<Engine>, device_id: Option<String>) -> Result<(), AppError> {
    engine.send(Command::SetDevice { device_id })
}

/// Choose the output quality. The output stream is reopened at the given rate.
#[tauri::command]
pub fn audio_set_quality(engine: State<Engine>, rate: u32) -> Result<(), AppError> {
    engine.send(Command::SetQuality { rate })
}

/// Replace the graphic-equaliser settings. Persistence belongs to the frontend
/// (they are device-local); this only updates the engine's shared snapshot.
#[tauri::command]
pub fn audio_set_equalizer(
    engine: State<Engine>,
    enabled: bool,
    gains: Vec<f32>,
    preamp: Option<f32>,
) {
    engine
        .shared()
        .set_equalizer(enabled, &gains, preamp.unwrap_or(0.0));
}

/// Current equaliser settings, so a reloaded webview can resync.
#[tauri::command]
pub fn audio_get_equalizer(engine: State<Engine>) -> EqualizerState {
    engine.shared().equalizer()
}

/// Replace the effects box settings. Persistence stays device-local in the
/// frontend; the engine only stores the clamped snapshot.
#[tauri::command]
pub fn audio_set_effects(engine: State<Engine>, effects: EffectsSettings) {
    engine.shared().set_effects(effects);
}

/// Current effect settings, so a reloaded webview can resync.
#[tauri::command]
pub fn audio_get_effects(engine: State<Engine>) -> EffectsSettings {
    engine.shared().effects()
}

/// Replace the look-ahead limiter settings. Persistence stays device-local in
/// the frontend; the engine only stores the clamped snapshot.
#[tauri::command]
pub fn audio_set_limiter(engine: State<Engine>, settings: LimiterSettings) {
    engine.shared().set_limiter(settings);
}

/// Current limiter settings, so a reloaded webview can resync.
#[tauri::command]
pub fn audio_get_limiter(engine: State<Engine>) -> LimiterSettings {
    engine.shared().limiter()
}

/// Stop playback and clear the loaded track.
#[tauri::command]
pub fn audio_stop(engine: State<Engine>) -> Result<(), AppError> {
    engine.send(Command::Stop)
}

/// Current playback snapshot, for the frontend's initial sync.
#[tauri::command]
pub fn audio_state(engine: State<Engine>) -> AudioState {
    engine.shared().snapshot()
}
