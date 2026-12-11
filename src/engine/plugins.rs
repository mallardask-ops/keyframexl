use super::Engine;
use super::automation::smooth_alpha;
use super::mixer::channel_gains;
use crate::sequence::Song;

/// Plugin instances one engine holds (reserved up front).
pub const MAX_PLUGINS: usize = 64;

impl Engine {
    /// Install a plugin instance built off the audio thread. Returns the one it
    /// replaces (same id), or the new one back when the table is full.
    pub fn adopt_plugin(
        &mut self,
        inst: crate::plugin::Instance,
    ) -> Option<crate::plugin::Instance> {
        if let Some(i) = self.plugins.iter().position(|p| p.id == inst.id) {
            return Some(std::mem::replace(&mut self.plugins[i], inst));
        }
        if self.plugins.len() >= self.plugins.capacity() {
            return Some(inst);
        }
        self.plugins.push(inst);
        None
    }

    /// Remove an instance; the caller frees it off the audio thread.
    pub fn take_plugin(&mut self, id: u64) -> Option<crate::plugin::Instance> {
        let i = self.plugins.iter().position(|p| p.id == id)?;
        Some(self.plugins.swap_remove(i))
    }

    pub fn plugin_ids(&self) -> impl Iterator<Item = u64> + '_ {
        self.plugins.iter().map(|p| p.id)
    }

    /// Due note-offs, then one process call per plugin instrument; its output
    /// goes into its channel's insert with the channel's volume and pan.
    /// Effect plugins keep their events for `mix`.
    pub(super) fn run_plugins(&mut self, song: &Song, frames: usize, block_clock: u64) {
        if self.plugins.is_empty() {
            return;
        }
        let end = block_clock + frames as u64;
        let n = frames * 2;
        // PDC: every channel lines up with the slowest plugin instrument.
        // The buses hold only the built-in instruments so far: delay them.
        let lat =
            |pl: &crate::plugin::Instance| pl.proc.lock().map(|p| p.latency(frames)).unwrap_or(0);
        self.src_latency = self
            .plugins
            .iter()
            .filter(|pl| {
                song.instruments
                    .iter()
                    .any(|i| i.plugin().is_some_and(|p| p.id == pl.id))
            })
            .map(lat)
            .max()
            .unwrap_or(0)
            .min(crate::plugin::MAX_PDC - 1);
        let tracks = song.mixer.len().max(1).min(self.buses.len());
        for (b, d) in self.buses[..tracks].iter_mut().zip(&mut self.bus_pdc) {
            d.run(&mut b[..n], self.src_latency);
        }
        for k in 0..self.plugins.len() {
            let pl = &mut self.plugins[k];
            pl.flush_fl_pitch(block_clock, end, (self.rate as u64 / 240).max(1));
            let mut i = 0;
            while i < pl.notes.len() {
                let (_, pitch, off) = pl.notes[i];
                if off < end {
                    let at = off.saturating_sub(block_clock).min(frames as u64 - 1) as u32;
                    pl.notes.swap_remove(i);
                    pl.push(crate::plugin::PluginEvent::NoteOff { at, pitch });
                } else {
                    i += 1;
                }
            }
            pl.events.sort_by_key(|e| e.at());
            let Some(inst) = song
                .instruments
                .iter()
                .find(|i| i.plugin().is_some_and(|p| p.id == pl.id))
            else {
                continue;
            };
            let io = &mut self.scratch[..n];
            io.fill(0.0);
            let mut wrote = 0;
            let mut lag = 0;
            if let Ok(mut proc) = pl.proc.lock() {
                lag = proc.latency(frames);
                let pairs = proc.extra_pairs().min(crate::plugin::MAX_EXTRA_PAIRS);
                if pairs == 0 {
                    proc.process(&pl.events, io, &self.plugin_transport);
                } else {
                    if self.extra.len() < pairs * n {
                        // Once per larger plugin or block size (like `scratch`).
                        self.extra.resize(pairs * n, 0.0);
                    }
                    self.extra[..pairs * n].fill(0.0);
                    wrote = proc
                        .process_multi(
                            &pl.events,
                            io,
                            &mut self.extra[..pairs * n],
                            n,
                            &self.plugin_transport,
                        )
                        .min(pairs);
                }
            }
            pl.events.clear();
            pl.level = io.iter().fold(0.0f32, |m, x| m.max(x.abs()));
            let wait = self.src_latency.saturating_sub(lag);
            pl.pdc.run(io, wait);
            for (k, d) in pl.pdc_extra.iter_mut().enumerate().take(wrote) {
                d.run(&mut self.extra[k * n..(k + 1) * n], wait);
            }
            let bus = (inst.mixer as usize).min(self.buses.len() - 1);
            let target = if inst.muted {
                [0.0; 2]
            } else {
                channel_gains(&self.auto, &self.live_params, inst).unwrap_or_else(|| inst.gains())
            };
            // A fresh instance starts at the channel's gains, not gliding to them.
            let mut g = pl.gain_state.unwrap_or(target);
            // Extra outputs go to their mixer tracks (FL: the plugin's output
            // routing); an unrouted one joins the main output.
            let outs = inst.plugin().map(|p| p.outs.as_slice()).unwrap_or(&[]);
            if g == target {
                let add = |d: &mut [f32], s: &[f32]| {
                    for (d, s) in d.as_chunks_mut::<2>().0.iter_mut().zip(s.chunks_exact(2)) {
                        d[0] += (s[0] as f64 * g[0]) as f32;
                        d[1] += (s[1] as f64 * g[1]) as f32;
                    }
                };
                add(&mut self.buses[bus][..n], io);
                for k in 0..wrote {
                    let to = outs
                        .get(k)
                        .map(|&t| t as usize)
                        .filter(|&t| t > 0 && t < self.buses.len())
                        .unwrap_or(bus);
                    add(&mut self.buses[to][..n], &self.extra[k * n..(k + 1) * n]);
                }
            } else {
                // Smooth the channel gain per sample, advancing the curve once
                // for the main output and every extra pair alike.
                let alpha = smooth_alpha(self.rate);
                let mut dest = [bus; crate::plugin::MAX_EXTRA_PAIRS];
                for (k, d) in dest.iter_mut().enumerate().take(wrote) {
                    *d = outs
                        .get(k)
                        .map(|&t| t as usize)
                        .filter(|&t| t > 0 && t < self.buses.len())
                        .unwrap_or(bus);
                }
                for i in 0..frames {
                    g[0] += (target[0] - g[0]) * alpha;
                    g[1] += (target[1] - g[1]) * alpha;
                    if (target[0] - g[0]).abs() < 1e-6 {
                        g[0] = target[0];
                    }
                    if (target[1] - g[1]).abs() < 1e-6 {
                        g[1] = target[1];
                    }
                    let f = &mut self.buses[bus][i * 2..i * 2 + 2];
                    f[0] += (io[i * 2] as f64 * g[0]) as f32;
                    f[1] += (io[i * 2 + 1] as f64 * g[1]) as f32;
                    for k in 0..wrote {
                        let s = &self.extra[k * n + i * 2..k * n + i * 2 + 2];
                        let f = &mut self.buses[dest[k]][i * 2..i * 2 + 2];
                        f[0] += (s[0] as f64 * g[0]) as f32;
                        f[1] += (s[1] as f64 * g[1]) as f32;
                    }
                }
            }
            pl.gain_state = Some(g);
        }
    }
}
