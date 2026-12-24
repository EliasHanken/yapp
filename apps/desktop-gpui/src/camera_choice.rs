//! The camera dropdown (camera slice 7), in the preview dialog and in Settings › Video:
//! the system's default first, then each camera, then the one you picked if it isn't
//! connected. Unlike a microphone, nothing stands in for a picked camera that's gone:
//! another one may show another room.

use gpui::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Role, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use yapp_client_core::ClientHandle;
use yapp_client_core::call::{Camera, ChosenCamera};

use crate::dropdown::{Dropdown, DropdownOption, Picked};
use crate::theme::Theme;

/// One option: the system's default, a camera that's there, or your pick while it isn't.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Row {
    pub label: String,
    pub selected: bool,
    /// What picking it keeps: a camera, or `None` to follow the system's default.
    pub camera: Option<ChosenCamera>,
    pub connected: bool,
}

/// The rows for the cameras `present`, with yours `chosen`.
pub(crate) fn rows(present: &[Camera], chosen: Option<&ChosenCamera>) -> Vec<Row> {
    let using = chosen.and_then(|c| c.find(present));
    let default = match present.iter().find(|c| c.is_default) {
        Some(c) => format!("System default ({})", c.name),
        None => "System default".to_owned(),
    };
    let mut rows = vec![Row {
        label: default,
        selected: chosen.is_none(),
        camera: None,
        connected: true,
    }];
    rows.extend(present.iter().map(|c| Row {
        label: c.name.clone(),
        selected: using == Some(c),
        camera: Some(ChosenCamera {
            id: c.id.clone(),
            name: c.name.clone(),
        }),
        connected: true,
    }));
    if let (Some(gone), None) = (chosen, using) {
        rows.push(Row {
            label: gone.name.clone(),
            selected: true,
            camera: Some(gone.clone()),
            connected: false,
        });
    }
    rows
}

/// What to say under the dropdown: the cameras couldn't be listed, there are none, or
/// yours isn't connected.
pub(crate) fn note(listed: &Result<Vec<Camera>, String>, rows: &[Row]) -> Option<String> {
    match listed {
        Err(why) => Some(format!("Couldn't look for cameras: {why}")),
        Ok(_) if rows.iter().any(|r| !r.connected) => Some(
            "The camera you picked isn't connected. Connect it, or pick another: YAPP won't \
             use a different one by itself."
                .to_owned(),
        ),
        Ok(present) if present.is_empty() => Some("No camera found.".to_owned()),
        Ok(_) => None,
    }
}

pub(crate) struct CameraChoice {
    theme: Theme,
    rt: tokio::runtime::Handle,
    client: ClientHandle,
    dropdown: Entity<Dropdown>,
    /// The cameras there were when last looked; `None` before that.
    listed: Option<Result<Vec<Camera>, String>>,
    _picked: Subscription,
}

impl CameraChoice {
    /// Knows of no cameras until told to [look](Self::look).
    pub(crate) fn new(
        rt: tokio::runtime::Handle,
        client: ClientHandle,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        let dropdown = cx.new(|cx| Dropdown::new("camera-choice", "Camera", theme, cx));
        let picked = cx.subscribe(&dropdown, |this, _, Picked(i): &Picked, cx| {
            this.pick(*i, cx)
        });
        CameraChoice {
            theme,
            rt,
            client,
            dropdown,
            listed: None,
            _picked: picked,
        }
    }

    pub(crate) fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        self.dropdown.update(cx, |d, cx| d.set_theme(theme, cx));
        cx.notify();
    }

    /// Look which cameras there are (again). Opens none.
    pub(crate) fn look(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.cameras().await });
        cx.spawn(async move |this, cx| {
            let listed = match job.await {
                Ok(listed) => listed.map_err(|e| e.to_string()),
                Err(e) => Err(e.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                this.listed = Some(listed);
                cx.notify();
            });
        })
        .detach();
    }

    fn rows(&self) -> Vec<Row> {
        let present = match &self.listed {
            Some(Ok(present)) => present.as_slice(),
            _ => &[],
        };
        rows(present, self.client.camera_settings().camera.as_ref())
    }

    /// Option `index` was picked: kept, and used by a preview at once and by a call the
    /// next time your camera is turned on.
    fn pick(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(row) = self.rows().into_iter().nth(index) {
            (self.client).change_camera_settings(|settings| settings.camera = row.camera);
            cx.notify();
        }
    }
}

impl Render for CameraChoice {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let rows = self.rows();
        let note = (self.listed.as_ref()).and_then(|listed| note(listed, &rows));
        let selected = rows.iter().position(|r| r.selected);
        let options = rows
            .into_iter()
            .map(|row| DropdownOption {
                detail: (!row.connected).then(|| "Not connected".into()),
                enabled: row.connected,
                ..DropdownOption::new(row.label)
            })
            .collect();
        (self.dropdown).update(cx, |d, cx| d.set_options(options, selected, cx));
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(self.dropdown.clone())
            .children(note.map(|note| {
                div()
                    .id("camera-choice-note")
                    .role(Role::Status)
                    .aria_label(note.clone())
                    .text_size(px(t.size.caption))
                    .text_color(t.colors.warning)
                    .child(note)
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn camera(id: &str, name: &str, is_default: bool) -> Camera {
        Camera {
            id: id.into(),
            name: name.into(),
            is_default,
        }
    }

    fn picked(rows: &[Row]) -> Vec<(&str, bool)> {
        let selected = rows.iter().filter(|r| r.selected);
        selected.map(|r| (r.label.as_str(), r.connected)).collect()
    }

    #[test]
    fn the_default_comes_first_and_names_the_camera_it_is() {
        let present = [camera("1", "Built-in", true), camera("2", "Desk", false)];
        let labels = |rows: &[Row]| rows.iter().map(|r| r.label.clone()).collect::<Vec<_>>();
        let all = rows(&present, None);
        assert_eq!(
            labels(&all),
            ["System default (Built-in)", "Built-in", "Desk"]
        );
        assert_eq!(picked(&all), [("System default (Built-in)", true)]);
        let desk = all[2].camera.clone();
        assert_eq!(picked(&rows(&present, desk.as_ref())), [("Desk", true)]);
    }

    #[test]
    fn a_picked_camera_that_is_gone_stays_the_pick_and_says_so() {
        let present = vec![camera("1", "Built-in", true)];
        let desk = ChosenCamera {
            id: "2".into(),
            name: "Desk".into(),
        };
        let all = rows(&present, Some(&desk));
        assert_eq!(picked(&all), [("Desk", false)]);
        let said = note(&Ok(present), &all).unwrap();
        assert!(said.contains("isn't connected"), "{said}");
    }

    #[test]
    fn no_camera_at_all_is_said() {
        let none = rows(&[], None);
        assert_eq!(
            note(&Ok(vec![]), &none).as_deref(),
            Some("No camera found.")
        );
        assert!(note(&Err("busy".into()), &none).unwrap().contains("busy"));
    }
}
