use std::{
    cell::RefCell,
    io,
    rc::Rc,
    sync::mpsc::{self, Sender},
    time::Duration,
};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use gio::{
    AskPasswordFlags, Cancellable, File, IOErrorEnum, MountMountFlags, MountOperation,
    MountOperationResult, PasswordSave, glib, prelude::*,
};

pub(crate) struct Prompt {
    pub message: String,
    pub message_offset: u16,
    form: Form,
    response: Sender<Response>,
}

enum Form {
    Credentials {
        fields: Vec<(Field, String)>,
        index: usize,
        guest: bool,
    },
    Question {
        choices: Vec<String>,
        selected: Option<usize>,
    },
}

#[derive(Clone, Copy)]
enum Field {
    Username,
    Domain,
    Password,
}

enum Response {
    Credentials(Vec<(Field, String)>),
    Guest,
    Choice(usize),
    Cancel,
}

impl Prompt {
    pub(crate) fn line(&self) -> String {
        match &self.form {
            Form::Credentials { fields, index, .. } => {
                let Some((field, value)) = fields.get(*index) else {
                    return "Sign in".into();
                };
                let label = match field {
                    Field::Username => "Username",
                    Field::Domain => "Domain",
                    Field::Password => "Password",
                };
                let display = if matches!(field, Field::Password) {
                    "•".repeat(value.chars().count())
                } else {
                    safe(value)
                };
                format!("{label}  {display}")
            }
            Form::Question { choices, selected } => selected
                .and_then(|index| {
                    choices.get(index).map(|choice| {
                        format!("{} / {}  {}", index + 1, choices.len(), safe(choice))
                    })
                })
                .unwrap_or_else(|| format!("{} choices · ↑ or ↓ to select", choices.len())),
        }
    }

    pub(crate) fn help(&self) -> &'static str {
        match &self.form {
            Form::Credentials { guest: true, .. } => {
                "Enter Continue · Tab Next field · F2 Guest · Esc Cancel"
            }
            Form::Credentials { .. } => "Enter Continue · Tab Next field · Esc Cancel",
            Form::Question { .. } => "↑ ↓ Select · PgUp/Dn Message · Enter Confirm · Esc Cancel",
        }
    }

    pub(crate) fn is_text(&self) -> bool {
        matches!(&self.form, Form::Credentials { .. })
    }

    pub(crate) fn paste(&mut self, value: &str) {
        if let Form::Credentials { fields, index, .. } = &mut self.form
            && let Some((_, text)) = fields.get_mut(*index)
        {
            text.extend(value.chars().filter(|ch| !ch.is_control()));
        }
    }

    pub(crate) fn handle(&mut self, key: KeyEvent) -> bool {
        if key.code == KeyCode::Esc {
            let _ = self.response.send(Response::Cancel);
            return true;
        }
        if let Form::Question { .. } = &self.form {
            if key.code == KeyCode::PageUp {
                self.message_offset = self.message_offset.saturating_sub(3);
                return false;
            }
            if key.code == KeyCode::PageDown {
                let max = u16::try_from(self.message.chars().count()).unwrap_or(u16::MAX);
                self.message_offset = self.message_offset.saturating_add(3).min(max);
                return false;
            }
        }
        let reply = match &mut self.form {
            Form::Credentials {
                fields,
                index,
                guest,
            } => match (key.code, key.modifiers) {
                (KeyCode::F(2), KeyModifiers::NONE) if *guest => Some(Response::Guest),
                (KeyCode::Enter, _) if *index + 1 >= fields.len() => {
                    Some(Response::Credentials(std::mem::take(fields)))
                }
                (KeyCode::Enter, _) => {
                    *index += 1;
                    None
                }
                (KeyCode::Tab, _) if !fields.is_empty() => {
                    *index = (*index + 1) % fields.len();
                    None
                }
                (KeyCode::BackTab, _) => {
                    *index = index.saturating_sub(1);
                    None
                }
                (code, modifiers) => {
                    if let Some((_, text)) = fields.get_mut(*index) {
                        match (code, modifiers) {
                            (KeyCode::Backspace, _) => {
                                text.pop();
                            }
                            (KeyCode::Char('u'), KeyModifiers::CONTROL) => text.clear(),
                            (KeyCode::Char(ch), KeyModifiers::NONE | KeyModifiers::SHIFT)
                                if !ch.is_control() =>
                            {
                                text.push(ch)
                            }
                            _ => {}
                        }
                    }
                    None
                }
            },
            Form::Question { choices, selected } if !choices.is_empty() => match key.code {
                KeyCode::Up => {
                    *selected =
                        Some(selected.map_or(choices.len() - 1, |index| index.saturating_sub(1)));
                    None
                }
                KeyCode::Down => {
                    *selected =
                        Some(selected.map_or(0, |index| (index + 1).min(choices.len() - 1)));
                    None
                }
                KeyCode::Enter => selected.map(Response::Choice),
                _ => None,
            },
            Form::Question { .. } => None,
        };
        if let Some(reply) = reply {
            let _ = self.response.send(reply);
            true
        } else {
            false
        }
    }
}

fn safe(text: &str) -> String {
    text.chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect()
}

fn ask(ui: &Sender<Prompt>, cancel: &Cancellable, message: &str, form: Form) -> Response {
    let (response, answers) = mpsc::channel();
    let message = message.lines().map(safe).collect::<Vec<_>>().join("\n");
    if ui
        .send(Prompt {
            message,
            message_offset: 0,
            form,
            response,
        })
        .is_err()
    {
        return Response::Cancel;
    }
    loop {
        if cancel.is_cancelled() {
            return Response::Cancel;
        }
        match answers.recv_timeout(Duration::from_millis(75)) {
            Ok(reply) => return reply,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return Response::Cancel,
        }
    }
}

// GVfs can release its last mount reference on the device monitor thread.
// A thread-local closure would abort during signal cleanup there.
fn question_handler(
    question_ui: Sender<Prompt>,
    question_cancel: Cancellable,
) -> glib::RustClosure {
    glib::RustClosure::new(move |args| {
        let operation = args[0].get::<MountOperation>().expect("mount operation");
        let message = args[1].get::<String>().expect("mount question");
        let choices = args[2]
            .get::<glib::StrV>()
            .expect("mount choices")
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>();
        match ask(
            &question_ui,
            &question_cancel,
            &message,
            Form::Question {
                choices,
                selected: None,
            },
        ) {
            Response::Choice(index) => {
                operation.set_choice(index as i32);
                operation.reply(MountOperationResult::Handled);
            }
            _ => operation.reply(MountOperationResult::Aborted),
        }
        None
    })
}

pub(crate) fn connect(uri: &str, cancel: &Cancellable, ui: &Sender<Prompt>) -> io::Result<()> {
    let context = glib::MainContext::new();
    context
        .with_thread_default(|| {
            let loop_ = glib::MainLoop::new(Some(&context), false);
            let operation = MountOperation::new();
            let password_ui = ui.clone();
            let password_cancel = cancel.clone();
            operation.connect_ask_password(move |operation, message, username, domain, flags| {
                if flags.contains(AskPasswordFlags::TCRYPT) {
                    operation.reply(MountOperationResult::Unhandled);
                    return;
                }
                let fields = [
                    (AskPasswordFlags::NEED_USERNAME, Field::Username, username),
                    (AskPasswordFlags::NEED_DOMAIN, Field::Domain, domain),
                    (AskPasswordFlags::NEED_PASSWORD, Field::Password, ""),
                ]
                .into_iter()
                .filter(|(flag, _, _)| flags.contains(*flag))
                .map(|(_, field, value)| (field, value.to_owned()))
                .collect();
                let guest = flags.contains(AskPasswordFlags::ANONYMOUS_SUPPORTED);
                let reply = ask(
                    &password_ui,
                    &password_cancel,
                    message,
                    Form::Credentials {
                        fields,
                        index: 0,
                        guest,
                    },
                );
                match reply {
                    Response::Credentials(fields) => {
                        operation.set_anonymous(false);
                        operation.set_password_save(PasswordSave::Never);
                        for (field, value) in fields {
                            match field {
                                Field::Username => operation.set_username(Some(&value)),
                                Field::Domain => operation.set_domain(Some(&value)),
                                Field::Password => operation.set_password(Some(&value)),
                            }
                        }
                        operation.reply(MountOperationResult::Handled);
                        operation.set_password(None);
                    }
                    Response::Guest => {
                        operation.set_anonymous(true);
                        operation.reply(MountOperationResult::Handled);
                    }
                    _ => operation.reply(MountOperationResult::Aborted),
                }
            });
            operation.connect_closure(
                "ask-question",
                false,
                question_handler(ui.clone(), cancel.clone()),
            );
            let result = Rc::new(RefCell::new(None));
            let done = Rc::clone(&result);
            let quit = loop_.clone();
            File::for_uri(uri).mount_enclosing_volume(
                MountMountFlags::NONE,
                Some(&operation),
                Some(cancel),
                move |outcome| {
                    *done.borrow_mut() = Some(outcome);
                    quit.quit();
                },
            );
            if result.borrow().is_none() {
                loop_.run();
            }
            match result.borrow_mut().take() {
                Some(Ok(())) => Ok(()),
                Some(Err(error)) if error.matches(IOErrorEnum::AlreadyMounted) => Ok(()),
                Some(Err(error)) => Err(io::Error::other(error)),
                None => Err(io::Error::other("Mount ended without a result")),
            }
        })
        .map_err(io::Error::other)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_field_masks_text_but_submits_the_original_value() {
        let (response, answers) = mpsc::channel();
        let mut prompt = Prompt {
            message: "Sign in".into(),
            message_offset: 0,
            form: Form::Credentials {
                fields: vec![(Field::Password, String::new())],
                index: 0,
                guest: false,
            },
            response,
        };
        prompt.paste("test-password");
        assert!(!prompt.line().contains("test-password"));
        assert!(prompt.line().ends_with(&"•".repeat(13)));
        assert!(prompt.handle(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)));
        let Response::Credentials(fields) = answers.recv().unwrap() else {
            panic!("expected credentials")
        };
        assert_eq!(fields[0].1, "test-password");
    }

    #[test]
    fn mount_question_can_be_finalized_on_another_thread() {
        let (ui, prompts) = mpsc::channel();
        let handler = question_handler(ui, Cancellable::new());
        let operation = MountOperation::new();
        operation.connect_closure("ask-question", false, handler.clone());
        drop(operation);
        std::thread::spawn(move || drop(handler)).join().unwrap();
        assert!(matches!(
            prompts.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        ));
    }

    #[test]
    fn server_question_requires_an_explicit_choice() {
        let (response, answers) = mpsc::channel();
        let mut prompt = Prompt {
            message: "Trust this host?".into(),
            message_offset: 0,
            form: Form::Question {
                choices: vec!["Continue".into(), "Cancel".into()],
                selected: None,
            },
            response,
        };
        assert!(!prompt.handle(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)));
        assert!(matches!(answers.try_recv(), Err(mpsc::TryRecvError::Empty)));
        assert!(!prompt.handle(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE)));
        assert!(prompt.handle(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)));
        assert!(matches!(answers.recv().unwrap(), Response::Choice(1)));
    }
}
