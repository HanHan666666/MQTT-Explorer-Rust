use gpui_kit::base::StyledExt as _;
use std::rc::Rc;

use gpui_kit::{
    component::{
        ActiveTheme, VirtualListScrollHandle,
        button::Button,
        input::{Input, InputState},
        table::{Column, DataTable, TableDelegate, TableState},
        v_virtual_list,
    },
    *,
};

const SAMPLE_COUNT: usize = 100_000;

// The row number is the stable synthetic ID in this fixed, immutable dataset.
// A real session must supply domain IDs independent of sort or viewport position.
struct SampleTable;

impl SampleTable {
    fn cell(row: usize, col: usize) -> String {
        match col {
            0 => format!("{:06}", row + 1),
            1 => format!("sample/devices/{:05}/temperature", row),
            2 => format!("{}.{:02} °C", 18 + row % 10, row % 100),
            3 => (row % 3).to_string(),
            _ => "Synthetic".to_owned(),
        }
    }
}

impl TableDelegate for SampleTable {
    fn columns_count(&self, _: &App) -> usize {
        5
    }
    fn rows_count(&self, _: &App) -> usize {
        SAMPLE_COUNT
    }
    fn column(&self, col: usize, _: &App) -> Column {
        match col {
            0 => Column::new("id", "ID").width(80.),
            1 => Column::new("topic", "Topic").width(280.),
            2 => Column::new("value", "Sample value").width(140.),
            3 => Column::new("qos", "QoS").width(70.),
            _ => Column::new("source", "Source").width(120.),
        }
    }
    fn render_td(
        &mut self,
        row: usize,
        col: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        Self::cell(row, col)
    }
    fn cell_label(&self, row: usize, col: usize, _: &App) -> Option<SharedString> {
        Some(Self::cell(row, col).into())
    }
}

pub struct Explorer {
    sizes: Rc<Vec<Size<Pixels>>>,
    list_scroll: VirtualListScrollHandle,
    table: Entity<TableState<SampleTable>>,
    input: Entity<InputState>,
    picker_status: String,
    picker_task: Option<Task<()>>,
}

impl Explorer {
    pub fn new(sizes: Vec<Size<Pixels>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            sizes: Rc::new(sizes),
            list_scroll: VirtualListScrollHandle::new(),
            picker_status: "No file selected".into(),
            picker_task: None,
            table: cx.new(|cx| TableState::new(SampleTable, window, cx)),
            input: cx.new(|cx| {
                InputState::new(window, cx).placeholder("Type here to test input and clipboard")
            }),
        }
    }
}

impl Explorer {
    fn select_file(&mut self, cx: &mut Context<Self>) {
        // The native dialog returns a path asynchronously. This probe never
        // opens or reads the selected file, and cancellation is an ordinary result.
        let response = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select a file for the dialog probe".into()),
        });
        self.picker_status = "Waiting for file selection…".into();
        cx.notify();
        self.picker_task = Some(cx.spawn(async move |view, cx| {
            let status = match response.await {
                Ok(Ok(Some(paths))) => paths
                    .first()
                    .and_then(|path| path.file_name())
                    .map(|name| format!("Selected: {}", name.to_string_lossy()))
                    .unwrap_or_else(|| "No file selected".into()),
                Ok(Ok(None)) => "Selection cancelled".into(),
                Ok(Err(error)) => format!("File dialog failed: {error}"),
                Err(_) => "File dialog closed unexpectedly".into(),
            };
            let _ = view.update(cx, |this, cx| {
                this.picker_status = status;
                cx.notify();
            });
        }));
    }
}

impl Render for Explorer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let background = theme.background;
        let foreground = theme.foreground;
        let muted = theme.muted_foreground;
        let surface = theme.sidebar;
        let border = theme.border;
        let accent = theme.accent;
        div().flex().flex_col().size_full().bg(background).text_color(foreground)
            .child(div().flex().items_center().justify_between().h(px(58.)).px_5().border_b_1().border_color(border)
                .child(div().font_semibold().text_lg().child("MQTT Explorer Next"))
                .child(div().text_sm().text_color(muted).child("PHASE 0  /  NATIVE UI SPIKE")))
            .child(div().flex().flex_1().min_h_0()
                .child(div().flex().flex_col().w(px(280.)).flex_shrink_0().h_full().bg(surface).border_r_1().border_color(border)
                    .child(div().px_4().pt_5().pb_3().text_xs().text_color(muted).child("WORKSPACE"))
                    .child(div().mx_3().p_3().rounded_md().bg(accent)
                        .child(div().font_semibold().child("Sample workspace"))
                        .child(div().text_sm().text_color(muted).child("No broker connected")))
                    .child(div().px_4().pt_5().child(Input::new(&self.input).aria_label("Input and clipboard test")))
                    .child(div().px_4().pt_2().text_xs().text_color(muted).child("Input probe · filtering is not implemented"))
                    .child(div().px_4().pt_3().child(Button::new("choose-file").outline().label("Test file picker").on_click(cx.listener(|this, _, _, cx| this.select_file(cx)))))
                    .child(div().px_4().pt_1().text_xs().text_color(muted).child(self.picker_status.clone()))
                    .child(div().px_4().pt_6().pb_2().text_xs().text_color(muted).child("SYNTHETIC TOPICS · 100,000"))
                    .child(div().flex_1().min_h_0().child(
                        // GPUI supplies the visible range plus any measurement row.
                        // Only that range becomes elements; size metadata is retained.
                        v_virtual_list(cx.entity().clone(), "sample-topics", self.sizes.clone(), |_, range, _, cx| {
                            let muted = cx.theme().muted_foreground;
                            range.map(|ix| div().w_full().h(px(30.)).px_4().flex().items_center().text_sm()
                                .child(div().text_color(muted).child("›  "))
                                .child(format!("device / {:05}", ix))).collect()
                        }).track_scroll(&self.list_scroll)
                    )))
                .child(div().flex().flex_col().flex_1().min_w_0().h_full()
                    .child(div().px_6().pt_6().pb_4()
                        .child(div().text_xs().text_color(muted).child("SAMPLE WORKSPACE  /  MESSAGES"))
                        .child(div().pt_2().font_semibold().text_xl().child("Message explorer"))
                        .child(div().pt_1().text_sm().text_color(muted).child("Generated data for virtualization testing. No network connection is active.")))
                    .child(div().mx_6().mb_4().p_3().rounded_md().bg(accent).text_sm()
                        .child("100,000 synthetic rows  ·  Scroll the topic list and message table to inspect virtualization"))
                    .child(div().flex_1().min_h_0().mx_6().mb_6().border_1().border_color(border).rounded_md()
                        .child(DataTable::new(&self.table).accessibility_label("Synthetic messages").bordered(false)))))
            .child(div().h(px(30.)).px_4().flex().items_center().border_t_1().border_color(border).text_xs().text_color(muted)
                .child("OFFLINE  ·  Synthetic data only"))
    }
}
