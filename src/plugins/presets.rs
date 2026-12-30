//! The presets a plugin brings (WL Studio): their names, told once it runs, which the app keeps as files
//! ([`crate::project_files::plugin_presets`]), and a pick of one, which goes to the running plugin.

use std::time::{Duration, Instant};

use super::builtin;
use super::host::{Host, Hosted, with};
use crate::song::ModuleInstance;
use crate::song::plugin::PluginRef;
use os_host::SharedPlugin;

/// A plugin and the names of the presets it brings.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Presets {
    /// `format:id`.
    pub uid: String,
    pub name: String,
    pub vendor: String,
    /// Its folder's name: the plugin's, with its format where it is installed in more than one.
    pub folder: String,
    pub names: Vec<String>,
}

/// After a preset a plugin may move its params a little later: they are read again at these times.
const LATER: [Duration; 3] = [
    Duration::ZERO,
    Duration::from_millis(400),
    Duration::from_millis(1500),
];

impl Host {
    /// The folder of plugin `uid`, called `name`.
    pub(super) fn preset_folder(&self, uid: &str, name: &str) -> String {
        let copies = (self.entries.iter()).filter(|e| !e.builtin && e.desc.name == name);
        let format = uid.split(':').next().unwrap_or_default();
        match copies.count() > 1 && format != "vst3" {
            true => format!("{name} ({})", format.to_uppercase()),
            false => name.to_owned(),
        }
    }

    /// Notes the presets of `plugin`, new here as `uid`, once a session.
    pub(super) fn note_presets(&mut self, uid: &str, plugin: &SharedPlugin) {
        if builtin::all().iter().any(|b| b.uid == uid) || !self.told.insert(uid.to_owned()) {
            return;
        }
        let Some(entry) = self.entries.iter().find(|e| e.desc.uid() == uid) else {
            return;
        };
        let names = plugin.lock().map(|p| p.presets()).unwrap_or_default();
        self.presets.push(Presets {
            uid: uid.to_owned(),
            name: entry.desc.name.clone(),
            vendor: entry.desc.vendor.clone(),
            folder: self.preset_folder(uid, &entry.desc.name),
            names,
        });
    }
}

/// The name of the folder of an installed plugin's presets.
pub fn folder(plugin: &super::Available) -> String {
    with(|host| host.preset_folder(&plugin.uid, &plugin.name))
}

/// The name of the folder of `plugin`'s presets.
pub fn folder_of(plugin: &PluginRef) -> String {
    with(|host| host.preset_folder(&plugin.uid(), &plugin.name))
}

/// The presets noted since the last call.
pub fn take_presets() -> Vec<Presets> {
    with(|host| std::mem::take(&mut host.presets))
}

/// Starts the plugin whose folder is called `folder` to ask for its presets, where it did not tell them yet; what
/// [`take_presets`] then gives. Whether there was one to ask.
pub fn presets_of(folder: &str) -> bool {
    with(|host| {
        let found = (host.entries.iter().filter(|e| !e.builtin)).find(|e| {
            let name = host.preset_folder(&e.desc.uid(), &e.desc.name);
            name.eq_ignore_ascii_case(folder)
        });
        let Some((desc, file)) = found.map(|e| (e.desc.clone(), e.file.clone())) else {
            return false;
        };
        let uid = desc.uid();
        if host.told.contains(&uid) {
            return false;
        }
        match super::host::start_instance(&file, &desc, None, host.rate_or_start()) {
            Ok(plugin) => host.note_presets(&uid, &plugin),
            Err(why) => {
                host.told.insert(uid);
                host.notices.insert(why);
            }
        }
        true
    })
}

/// The state a running copy of `plugin` has now, else the one `plugin` was saved with.
pub fn current_state(plugin: &PluginRef) -> Option<Vec<u8>> {
    let running = with(|host| {
        let uid = plugin.uid();
        let live = host.live.values().filter(|h| h.uid == uid);
        live.filter_map(|h| h.plugin.lock().ok()?.save_state())
            .next()
    });
    running.or_else(|| Some(plugin.state.to_vec()).filter(|s| !s.is_empty()))
}

/// Preset `index` of plugin `uid`'s own for plugin module `module` on the channel with id `channel_id`, which runs it.
/// The module's params follow ([`super::adopt_params`]).
pub fn load_preset(
    channel_id: i32,
    module: &ModuleInstance,
    uid: &str,
    index: usize,
) -> Result<(), String> {
    with(|host| {
        let key = (channel_id, module.instance_id);
        let hosted = host
            .live
            .get_mut(&key)
            .ok_or("The plugin is not running.")?;
        if hosted.uid != uid {
            return Err(format!(
                "The preset is for another plugin, not {}.",
                hosted.name
            ));
        }
        let loaded = (hosted.plugin.lock().map_err(|_| "The plugin stopped.")?).load_preset(index);
        if !loaded {
            return Err(format!("{} did not take the preset.", hosted.name));
        }
        hosted.follow();
        Ok(())
    })
}

impl Hosted {
    /// Its params are to be read again, now and a little later.
    pub(super) fn follow(&mut self) {
        let now = Instant::now();
        self.follow = LATER.iter().rev().map(|&wait| now + wait).collect();
    }

    /// The params' values, where it is time to read them.
    pub(super) fn followed(&mut self) -> Option<Vec<f32>> {
        let due = *self.follow.last()?;
        os_host::wake();
        if Instant::now() < due {
            return None;
        }
        self.follow.pop();
        let mut plugin = self.plugin.lock().ok()?;
        plugin.idle();
        plugin.refresh();
        let value = |id: &u32| plugin.param_value(*id).unwrap_or(0.0) as f32;
        Some(self.ids.iter().map(value).collect())
    }
}
