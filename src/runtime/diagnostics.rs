use std::collections::{BTreeMap, VecDeque};

use crate::{Context, Entity, World};

mod report;
pub use report::write_panic_report;

const HISTORY_LIMIT: usize = 6;
const MAX_COMMAND_BYTES: usize = 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConsoleMode {
    Local,
    ReadOnly,
}

#[derive(Debug, thiserror::Error, Eq, PartialEq)]
pub enum InspectorError {
    #[error("field name must be a nonempty ASCII identifier")]
    InvalidName,
    #[error("field already registered")]
    DuplicateField,
    #[error("unknown field")]
    UnknownField,
    #[error("entity or component is missing")]
    MissingComponent,
    #[error("field is read-only")]
    ReadOnly,
    #[error("value must be finite")]
    NonFinite,
}

type ReadField = Box<dyn Fn(&World, Entity) -> Option<f32>>;
type WriteField = Box<dyn Fn(&mut World, Entity, f32) -> Option<()>>;

struct Field {
    read: ReadField,
    write: Option<WriteField>,
}

/// Explicit registrations for a game's inspectable component fields.
#[derive(Default)]
pub struct FieldInspector {
    fields: BTreeMap<String, Field>,
}

impl FieldInspector {
    /// Register a named field. Periods may be used for namespacing.
    pub fn register_f32<T: 'static>(
        &mut self,
        name: &str,
        read: fn(&T) -> f32,
        write: Option<fn(&mut T, f32)>,
    ) -> Result<(), InspectorError> {
        if name.is_empty()
            || name.len() > MAX_COMMAND_BYTES / 2
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.'))
        {
            return Err(InspectorError::InvalidName);
        }
        let std::collections::btree_map::Entry::Vacant(entry) = self.fields.entry(name.into())
        else {
            return Err(InspectorError::DuplicateField);
        };
        entry.insert(Field {
            read: Box::new(move |world, entity| world.get::<T>(entity).map(read)),
            write: write.map(|write| {
                Box::new(move |world: &mut World, entity, value| {
                    world
                        .get_mut::<T>(entity)
                        .map(|component| write(component, value))
                }) as WriteField
            }),
        });
        Ok(())
    }

    pub fn get(&self, world: &World, entity: Entity, name: &str) -> Result<f32, InspectorError> {
        let field = self.fields.get(name).ok_or(InspectorError::UnknownField)?;
        (field.read)(world, entity).ok_or(InspectorError::MissingComponent)
    }

    fn set(
        &self,
        world: &mut World,
        entity: Entity,
        name: &str,
        value: f32,
    ) -> Result<(), InspectorError> {
        if !value.is_finite() {
            return Err(InspectorError::NonFinite);
        }
        let field = self.fields.get(name).ok_or(InspectorError::UnknownField)?;
        let write = field.write.as_ref().ok_or(InspectorError::ReadOnly)?;
        write(world, entity, value).ok_or(InspectorError::MissingComponent)
    }
}

/// Command processing for an application-supplied local console.
pub struct DebugConsole {
    mode: ConsoleMode,
    inspector: FieldInspector,
    history: VecDeque<String>,
}

impl DebugConsole {
    pub fn new(mode: ConsoleMode, inspector: FieldInspector) -> Self {
        Self {
            mode,
            inspector,
            history: VecDeque::new(),
        }
    }

    /// The latest command responses, oldest first. Raw command lines are not retained.
    pub fn history(&self) -> impl Iterator<Item = &str> {
        self.history.iter().map(String::as_str)
    }

    /// Run one command from the variable update callback. The application supplies
    /// the world, selected entity, and local or read-only policy.
    pub fn execute(&mut self, line: &str, ctx: &mut Context, world: &mut World, entity: Entity) {
        let response = self.command(line, ctx, world, entity);
        if self.history.len() == HISTORY_LIMIT {
            self.history.pop_front();
        }
        self.history.push_back(response);
    }

    fn command(&self, line: &str, ctx: &mut Context, world: &mut World, entity: Entity) -> String {
        if line.len() > MAX_COMMAND_BYTES {
            return "Command too long".into();
        }
        let mut words = line.split_ascii_whitespace();
        let (command, first, second, extra) =
            (words.next(), words.next(), words.next(), words.next());
        let read_only = self.mode == ConsoleMode::ReadOnly;
        match (command, first, second, extra) {
            (Some("help"), None, None, None) => match self.mode {
                ConsoleMode::Local => {
                    "HELP / PAUSE / STEP / RESUME / INSPECT / GET FIELD / SET FIELD VALUE".into()
                }
                ConsoleMode::ReadOnly => "HELP / INSPECT / GET FIELD".into(),
            },
            (Some("pause" | "resume" | "step" | "set"), _, _, _) if read_only => {
                "Read-only console".into()
            }
            (Some("pause"), None, None, None) => {
                ctx.set_simulation_paused(true);
                "Pause requested".into()
            }
            (Some("resume"), None, None, None) => {
                ctx.set_simulation_paused(false);
                "Resume requested".into()
            }
            (Some("step"), None, None, None) => if ctx.request_fixed_step() {
                "Step queued"
            } else {
                "Pause before stepping"
            }
            .into(),
            (Some("inspect"), None, None, None) => {
                use std::fmt::Write as _;
                let mut summary = String::new();
                for name in self.inspector.fields.keys() {
                    if let Ok(value) = self.inspector.get(world, entity, name) {
                        if !summary.is_empty() {
                            summary.push_str(" / ");
                        }
                        let _ = write!(summary, "{name}: {value:.3}");
                    }
                }
                if summary.is_empty() {
                    "No registered fields on entity".into()
                } else {
                    summary
                }
            }
            (Some("get"), Some(field), None, None) => {
                self.inspector.get(world, entity, field).map_or_else(
                    |error| error.to_string(),
                    |value| format!("{field}: {value:.3}"),
                )
            }
            (Some("set"), Some(field), Some(value), None) => {
                if !ctx.can_edit_simulation() {
                    return "Edit between ticks while paused".into();
                }
                let Ok(value) = value.parse::<f32>() else {
                    return InspectorError::NonFinite.to_string();
                };
                match self.inspector.set(world, entity, field, value) {
                    Ok(()) => "Field updated".into(),
                    Err(error) => error.to_string(),
                }
            }
            _ => "Invalid command. Try help".into(),
        }
    }
}
