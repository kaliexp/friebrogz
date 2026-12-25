//! `chrome.storage` areas. `local` and `sync` share one file-backed map; `session` is in memory.

use std::fs;
use std::io;
use std::path::PathBuf;

use serde_json::{Map, Value, json};

use crate::util;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Area {
    /// `local` and `sync`.
    Local,
    Session,
}

#[derive(Debug)]
pub struct Storage {
    path: PathBuf,
    local: Map<String, Value>,
    session: Map<String, Value>,
    dirty: bool,
}

fn key_list(keys: &Value) -> Result<Vec<&str>, String> {
    match keys {
        Value::String(s) => Ok(vec![s.as_str()]),
        Value::Array(a) => a
            .iter()
            .map(|k| k.as_str().ok_or_else(|| "Invalid key".to_string()))
            .collect(),
        _ => Err("Invalid keys".into()),
    }
}

impl Storage {
    /// Loads `path`; a missing file is empty and a corrupt one is moved to `<path>.bak`.
    pub fn load(path: PathBuf) -> Storage {
        let local = match fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<Value>(&text) {
                Ok(Value::Object(m)) => m,
                _ => {
                    log::warn!("corrupt extension storage {}", path.display());
                    util::quarantine(&path);
                    Map::new()
                }
            },
            Err(e) => {
                if e.kind() != io::ErrorKind::NotFound {
                    log::warn!("cannot read {}: {e}", path.display());
                }
                Map::new()
            }
        };
        Storage {
            path,
            local,
            session: Map::new(),
            dirty: false,
        }
    }

    pub fn path(&self) -> &PathBuf {
        &self.path
    }

    fn map(&self, area: Area) -> &Map<String, Value> {
        match area {
            Area::Local => &self.local,
            Area::Session => &self.session,
        }
    }

    fn map_mut(&mut self, area: Area) -> &mut Map<String, Value> {
        match area {
            Area::Local => &mut self.local,
            Area::Session => &mut self.session,
        }
    }

    /// `null` returns everything, a string or array of strings returns those keys that exist,
    /// and an object returns its keys with the object's values as defaults.
    pub fn get(&self, area: Area, keys: &Value) -> Result<Value, String> {
        let map = self.map(area);
        match keys {
            Value::Null => Ok(Value::Object(map.clone())),
            Value::Object(defaults) => {
                let mut out = Map::new();
                for (k, d) in defaults {
                    out.insert(k.clone(), map.get(k).unwrap_or(d).clone());
                }
                Ok(Value::Object(out))
            }
            other => {
                let mut out = Map::new();
                for k in key_list(other)? {
                    if let Some(v) = map.get(k) {
                        out.insert(k.to_string(), v.clone());
                    }
                }
                Ok(Value::Object(out))
            }
        }
    }

    /// Stores the items and returns the `{key: {oldValue?, newValue}}` changes.
    pub fn set(&mut self, area: Area, items: &Value) -> Result<Value, String> {
        let Value::Object(items) = items else {
            return Err("Invalid items: expected an object".into());
        };
        let map = self.map_mut(area);
        let mut changes = Map::new();
        for (k, v) in items {
            let old = map.insert(k.clone(), v.clone());
            if old.as_ref() != Some(v) {
                let mut c = Map::new();
                if let Some(old) = old {
                    c.insert("oldValue".into(), old);
                }
                c.insert("newValue".into(), v.clone());
                changes.insert(k.clone(), Value::Object(c));
            }
        }
        if !changes.is_empty() && area == Area::Local {
            self.dirty = true;
        }
        Ok(Value::Object(changes))
    }

    /// Removes keys and returns the `{key: {oldValue}}` changes.
    pub fn remove(&mut self, area: Area, keys: &Value) -> Result<Value, String> {
        let names: Vec<String> = key_list(keys)?.into_iter().map(str::to_string).collect();
        let map = self.map_mut(area);
        let mut changes = Map::new();
        for k in names {
            if let Some(old) = map.remove(&k) {
                changes.insert(k, json!({ "oldValue": old }));
            }
        }
        if !changes.is_empty() && area == Area::Local {
            self.dirty = true;
        }
        Ok(Value::Object(changes))
    }

    pub fn clear(&mut self, area: Area) -> Value {
        let map = self.map_mut(area);
        let mut changes = Map::new();
        for (k, old) in std::mem::take(map) {
            changes.insert(k, json!({ "oldValue": old }));
        }
        if !changes.is_empty() && area == Area::Local {
            self.dirty = true;
        }
        Value::Object(changes)
    }

    /// Byte length of the compact JSON of the selected items (0 when nothing is selected).
    /// `null` selects everything.
    pub fn bytes_in_use(&self, area: Area, keys: &Value) -> Result<u64, String> {
        let selected = match keys {
            Value::Null => Value::Object(self.map(area).clone()),
            Value::Object(_) => return Err("Invalid keys".into()),
            other => self.get(area, other)?,
        };
        match &selected {
            Value::Object(m) if m.is_empty() => Ok(0),
            v => Ok(serde_json::to_string(v).map_or(0, |s| s.len() as u64)),
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Writes the persistent area when it changed.
    pub fn flush(&mut self) -> io::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        let data = serde_json::to_vec(&self.local).map_err(io::Error::other)?;
        util::write_atomic(&self.path, &data)?;
        self.dirty = false;
        Ok(())
    }
}
