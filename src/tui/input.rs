use std::collections::VecDeque;
use unicode_width::UnicodeWidthChar;

const MAX_UNDO_STEPS: usize = 100;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum EditGroup {
    #[default]
    None,
    InsertWord,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct InputBuffer {
    text: String,
    cursor: usize,
    history: Vec<String>,
    history_index: Option<usize>,
    /// 浏览前的原草稿暂存（B8-R2）：`Some` = 有一份未发送草稿正等待还原。
    /// 同值快照替换不清空；列表真变化且游标锚点失效时也保留——`↓` 仍可
    /// 精确取回；用户编辑（leave_history）即接管所有权并丢弃。
    draft: Option<String>,
    generation: u64,
    /// 连续视觉上下行移动时记住的目标列。
    preferred_col: Option<usize>,
    undo_stack: VecDeque<(String, usize)>,
    redo_stack: Vec<(String, usize)>,
    last_edit: EditGroup,
}

impl InputBuffer {
    pub fn new(history: Vec<String>) -> Self {
        Self {
            history,
            ..Self::default()
        }
    }

    pub fn from_text(text: String) -> Self {
        let cursor = text.len();
        Self {
            text,
            cursor,
            ..Self::default()
        }
    }

    pub fn clear(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.text.clear();
        self.cursor = 0;
        self.history_index = None;
        self.draft = None;
        self.preferred_col = None;
        self.clear_undo();
    }

    pub fn take(&mut self) -> String {
        self.generation = self.generation.wrapping_add(1);
        let value = std::mem::take(&mut self.text);
        self.cursor = 0;
        self.history_index = None;
        self.draft = None;
        self.preferred_col = None;
        self.clear_undo();
        value
    }

    /// 只读视图（弹框预填/提交校验用；不改变光标与历史状态）。
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn remember(&mut self, value: String) {
        if value.trim().is_empty() {
            return;
        }
        if self.history.last() != Some(&value) {
            self.history.push(value);
        }
        self.history_index = None;
        self.draft = None;
    }

    /// Host 快照的权威历史整表替换（AG-DOGFOOD-8 / HIST-TUI-1 T3 +
    /// B8-R2）：
    /// - **列表未变**（同 Session 重复快照）：完全不动——浏览游标与原草
    ///   稿暂存均保持有效；
    /// - **列表真变化**（其它客户端新提交/重连/切会话）：正在浏览时按
    ///   “当前召回值”锚点迁移游标（窗口滑动/压缩使锚点消失时复位为
    ///   None），**原草稿暂存保留**，`↓` 仍可精确还原；
    /// - 当前未发送正文永不被动。
    pub fn replace_history(&mut self, history: Vec<String>) {
        if self.history == history {
            return;
        }
        if let Some(index) = self.history_index
            && let Some(anchor) = self.history.get(index).cloned()
        {
            self.history_index = history.iter().position(|entry| *entry == anchor);
        } else {
            self.history_index = None;
        }
        self.history = history;
    }

    /// 会话/selection 变化时的整体退役（AG-DOGFOOD-8 / B8-R2-1 同类）：
    /// 旧会话的浏览游标、待还原暂存与撤销/重做栈一并作废，不得经新会话的
    /// ↑↓ 或 Ctrl+Z/Ctrl+Shift+Z 复原；新列表只能是新会话自己的权威投影。
    /// 与同会话 `replace_history` 的“保留暂存 + 值锚迁移”是两条不同规则。
    pub fn retire_history(&mut self, history: Vec<String>) {
        self.history = history;
        self.history_index = None;
        self.draft = None;
        self.clear_undo();
    }

    pub fn insert_char(&mut self, ch: char) {
        let grouped = !ch.is_whitespace() && self.last_edit == EditGroup::InsertWord;
        if !grouped {
            self.push_undo();
        }
        self.last_edit = if ch.is_whitespace() {
            EditGroup::None
        } else {
            EditGroup::InsertWord
        };
        self.preferred_col = None;
        self.generation = self.generation.wrapping_add(1);
        self.leave_history();
        self.text.insert(self.cursor, ch);
        self.cursor += ch.len_utf8();
    }

    /// Inserts a line break (Shift+Enter), turning the input into a
    /// multi-line message.
    pub fn insert_newline(&mut self) {
        self.insert_char('\n');
    }

    pub fn insert_str(&mut self, value: &str) {
        if value.is_empty() {
            return;
        }
        self.push_undo();
        self.last_edit = EditGroup::None;
        self.preferred_col = None;
        self.generation = self.generation.wrapping_add(1);
        self.leave_history();
        self.text.insert_str(self.cursor, value);
        self.cursor += value.len();
    }

    /// 粘贴入口（bracketed paste 与 Ctrl+V 系统剪贴板共用）：把终端送来的
    /// 行分隔归一为 `\n` 再入草稿。终端在 bracketed paste 中把粘贴换行发为
    /// `\r`（xterm/Terminal.app 键盘等价行为）或 `\r\n`，而本缓冲的行模型、
    /// 渲染与提交都以 `\n` 为准——未归一化时多段文本会视觉塌成一行，提交
    /// 内容也携带原始 CR（PASTE-1）。Unicode 行/段分隔符一并归一，输入法
    /// 富文本源粘贴不再依赖终端是否转换。
    pub fn insert_paste(&mut self, value: &str) {
        let normalized = normalize_pasted_newlines(value);
        self.insert_str(&normalized);
    }

    /// 召回的插话回填（ESC 栈式召回多次使用）：先发的想法靠前——
    /// 新召回的整行插到现有内容**之前**、换行分隔。召回顺序是 LIFO
    ///（steer3 先回），prepend 语义使多次召回后按发送顺序排列
    /// （steer1\nsteer2\nsteer3）；用户在召回后新敲的字自然排在最后。
    pub fn prepend_recalled_line(&mut self, text: &str) {
        let existing = self.take();
        if existing.is_empty() {
            self.insert_str(text);
        } else {
            self.insert_str(&format!("{text}\n{existing}"));
        }
    }

    pub fn backspace(&mut self) {
        self.leave_history();
        if self.cursor == 0 {
            return;
        }
        self.push_undo();
        self.last_edit = EditGroup::None;
        self.preferred_col = None;
        let previous = previous_boundary(&self.text, self.cursor);
        self.generation = self.generation.wrapping_add(1);
        self.text.drain(previous..self.cursor);
        self.cursor = previous;
    }

    pub fn delete(&mut self) {
        self.leave_history();
        if self.cursor >= self.text.len() {
            return;
        }
        self.push_undo();
        self.last_edit = EditGroup::None;
        self.preferred_col = None;
        let next = next_boundary(&self.text, self.cursor);
        self.generation = self.generation.wrapping_add(1);
        self.text.drain(self.cursor..next);
    }

    pub fn left(&mut self) {
        self.preferred_col = None;
        self.last_edit = EditGroup::None;
        self.cursor = previous_boundary(&self.text, self.cursor);
    }

    pub fn right(&mut self) {
        self.preferred_col = None;
        self.last_edit = EditGroup::None;
        self.cursor = next_boundary(&self.text, self.cursor);
    }

    /// 按视觉行向上移动一格；若已在第 0 视觉行则返回 false（交给历史/滚动）。
    pub fn move_up_visual(&mut self, width: usize) -> bool {
        let (row, col) = self.cursor_position(width);
        if row == 0 {
            return false;
        }
        let target_col = *self.preferred_col.get_or_insert(col);
        self.last_edit = EditGroup::None;
        self.cursor = self.char_index_on_visual_row(width, row - 1, target_col);
        true
    }

    /// 按视觉行向下移动一格；若已在末视觉行则返回 false（交给历史/滚动）。
    pub fn move_down_visual(&mut self, width: usize) -> bool {
        let total = self.line_count(width);
        let (row, col) = self.cursor_position(width);
        if row + 1 >= total {
            return false;
        }
        let target_col = *self.preferred_col.get_or_insert(col);
        self.last_edit = EditGroup::None;
        self.cursor = self.char_index_on_visual_row(width, row + 1, target_col);
        true
    }

    /// Move between logical lines without changing the draft or its history.
    pub fn previous_line(&mut self) {
        self.preferred_col = None;
        self.last_edit = EditGroup::None;
        let start = self.text[..self.cursor].rfind('\n').map_or(0, |i| i + 1);
        if start == 0 {
            return;
        }
        let previous_end = start - 1;
        let previous_start = self.text[..previous_end].rfind('\n').map_or(0, |i| i + 1);
        let column = self.text[start..self.cursor].chars().count();
        self.cursor = previous_start
            + self.text[previous_start..previous_end]
                .char_indices()
                .nth(column)
                .map_or(previous_end - previous_start, |(i, _)| i);
    }

    pub fn next_line(&mut self) {
        self.preferred_col = None;
        self.last_edit = EditGroup::None;
        let start = self.text[..self.cursor].rfind('\n').map_or(0, |i| i + 1);
        let Some(end) = self.text[self.cursor..].find('\n').map(|i| self.cursor + i) else {
            return;
        };
        let next_start = end + 1;
        let next_end = self.text[next_start..]
            .find('\n')
            .map_or(self.text.len(), |i| next_start + i);
        let column = self.text[start..self.cursor].chars().count();
        self.cursor = next_start
            + self.text[next_start..next_end]
                .char_indices()
                .nth(column)
                .map_or(next_end - next_start, |(i, _)| i);
    }

    pub fn home(&mut self) {
        self.preferred_col = None;
        self.last_edit = EditGroup::None;
        self.cursor = 0;
    }

    pub fn end(&mut self) {
        self.preferred_col = None;
        self.last_edit = EditGroup::None;
        self.cursor = self.text.len();
    }

    /// 跳到当前逻辑行首（Ctrl+A / Home）。
    pub fn line_start(&mut self) {
        self.preferred_col = None;
        self.last_edit = EditGroup::None;
        self.cursor = self.text[..self.cursor].rfind('\n').map_or(0, |i| i + 1);
    }

    /// 跳到当前逻辑行尾（Ctrl+E / End）。
    pub fn line_end(&mut self) {
        self.preferred_col = None;
        self.last_edit = EditGroup::None;
        self.cursor = self.text[self.cursor..]
            .find('\n')
            .map_or(self.text.len(), |i| self.cursor + i);
    }

    /// 按词向左移动（Alt+Left / Ctrl+Left / Alt+B）。
    pub fn move_word_left(&mut self) {
        self.preferred_col = None;
        self.last_edit = EditGroup::None;
        self.cursor = word_left_boundary(&self.text, self.cursor);
    }

    /// 按词向右移动（Alt+Right / Ctrl+Right / Alt+F）。
    pub fn move_word_right(&mut self) {
        self.preferred_col = None;
        self.last_edit = EditGroup::None;
        self.cursor = word_right_boundary(&self.text, self.cursor);
    }

    /// 向左删除一个词（Ctrl+W / Alt+Backspace）。
    pub fn delete_word_back(&mut self) {
        self.leave_history();
        let target = word_left_boundary(&self.text, self.cursor);
        if target == self.cursor {
            return;
        }
        self.push_undo();
        self.last_edit = EditGroup::None;
        self.preferred_col = None;
        self.text.drain(target..self.cursor);
        self.cursor = target;
        self.generation = self.generation.wrapping_add(1);
    }

    /// 删除光标到当前逻辑行首（Ctrl+U）。
    pub fn delete_to_line_start(&mut self) {
        self.leave_history();
        let start = self.text[..self.cursor].rfind('\n').map_or(0, |i| i + 1);
        if start == self.cursor {
            return;
        }
        self.push_undo();
        self.last_edit = EditGroup::None;
        self.preferred_col = None;
        self.text.drain(start..self.cursor);
        self.cursor = start;
        self.generation = self.generation.wrapping_add(1);
    }

    /// 删除光标到当前逻辑行尾（Ctrl+K）；若已在行尾则合并下一行。
    pub fn delete_to_line_end(&mut self) {
        self.leave_history();
        if self.cursor >= self.text.len() {
            return;
        }
        let end = match self.text[self.cursor..].find('\n') {
            Some(0) => self.cursor + 1,
            Some(offset) => self.cursor + offset,
            None => self.text.len(),
        };
        self.push_undo();
        self.last_edit = EditGroup::None;
        self.preferred_col = None;
        self.text.drain(self.cursor..end);
        self.generation = self.generation.wrapping_add(1);
    }

    /// 撤销上一次编辑（Ctrl+Z）。
    pub fn undo(&mut self) -> bool {
        let Some((prev_text, prev_cursor)) = self.undo_stack.pop_back() else {
            return false;
        };
        self.redo_stack.push((self.text.clone(), self.cursor));
        self.text = prev_text;
        self.cursor = prev_cursor.min(self.text.len());
        self.last_edit = EditGroup::None;
        self.preferred_col = None;
        self.leave_history();
        self.generation = self.generation.wrapping_add(1);
        true
    }

    /// 重做最近撤销的编辑（Ctrl+Shift+Z / Alt+Shift+Z）。
    pub fn redo(&mut self) -> bool {
        let Some((next_text, next_cursor)) = self.redo_stack.pop() else {
            return false;
        };
        if self.undo_stack.len() >= MAX_UNDO_STEPS {
            self.undo_stack.pop_front();
        }
        self.undo_stack.push_back((self.text.clone(), self.cursor));
        self.text = next_text;
        self.cursor = next_cursor.min(self.text.len());
        self.last_edit = EditGroup::None;
        self.preferred_col = None;
        self.leave_history();
        self.generation = self.generation.wrapping_add(1);
        true
    }

    fn push_undo(&mut self) {
        if self.undo_stack.len() >= MAX_UNDO_STEPS {
            self.undo_stack.pop_front();
        }
        self.undo_stack.push_back((self.text.clone(), self.cursor));
        self.redo_stack.clear();
    }

    fn clear_undo(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.last_edit = EditGroup::None;
    }

    pub fn history_is_empty(&self) -> bool {
        self.history.is_empty()
    }

    pub fn is_browsing_history(&self) -> bool {
        self.history_index.is_some()
    }

    /// 是否还有一份被浏览打断但待恢复的草稿（B8-R2-3：真实 ↓ 路由需要
    /// 它判断“空历史但可还原”，不能只看条目数）。
    pub fn has_pending_history_draft(&self) -> bool {
        self.draft.is_some()
    }

    pub fn history_previous(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let next = match self.history_index {
            None => {
                // 首次 ↑ 暂存原草稿；被快照打断后重新进入浏览时不覆盖
                // 仍待还原的原草稿（B8-R2）。
                if self.draft.is_none() {
                    self.draft = Some(self.text.clone());
                }
                self.history.len() - 1
            }
            Some(0) => 0,
            Some(index) => index - 1,
        };
        self.history_index = Some(next);
        self.generation = self.generation.wrapping_add(1);
        self.text = self.history[next].clone();
        self.cursor = self.text.len();
    }

    pub fn history_next(&mut self) {
        if self.history_index.is_none() {
            // B8-R2：游标已被列表替换打断时，暂存的原草稿仍可经 ↓ 取回
            // （仅一次；正常浏览流程在此状态下没有暂存）。
            if let Some(draft) = self.draft.take() {
                self.generation = self.generation.wrapping_add(1);
                self.text = draft;
                self.cursor = self.text.len();
            }
            return;
        }
        let index = self.history_index.expect("checked above");
        if index + 1 < self.history.len() {
            let next = index + 1;
            self.history_index = Some(next);
            self.text = self.history[next].clone();
        } else {
            self.history_index = None;
            self.text = self.draft.take().unwrap_or_default();
        }
        self.generation = self.generation.wrapping_add(1);
        self.cursor = self.text.len();
    }

    /// Number of visual rows the input occupies when wrapped at `width`,
    /// accounting for explicit line breaks. Always at least one.
    pub fn line_count(&self, width: usize) -> usize {
        let width = width.max(1);
        let mut rows = 1usize;
        let mut column = 0usize;
        for ch in self.text.chars() {
            let ch_width = UnicodeWidthChar::width(ch).unwrap_or(0);
            if ch == '\n' {
                rows += 1;
                column = 0;
            } else if column + ch_width > width {
                rows += 1;
                column = ch_width;
            } else {
                column += ch_width;
            }
        }
        rows
    }

    /// The (row, column) of the cursor within the wrapped input.
    pub fn cursor_position(&self, width: usize) -> (usize, usize) {
        let width = width.max(1);
        let mut row = 0usize;
        let mut column = 0usize;
        for (index, ch) in self.text.char_indices() {
            let ch_width = UnicodeWidthChar::width(ch).unwrap_or(0);
            if index >= self.cursor {
                // 软折行边界归属下一视觉行第 0 列：若光标所指下一字符不是 '\n'
                // 且在该宽下已折到下一行，与 `char_index_on_visual_row` 严格互逆。
                if ch != '\n' && column + ch_width > width {
                    row += 1;
                    column = 0;
                }
                break;
            }
            if ch == '\n' {
                row += 1;
                column = 0;
            } else if column + ch_width > width {
                row += 1;
                column = ch_width;
            } else {
                column += ch_width;
            }
        }
        (row, column)
    }

    /// 每个视觉行的文本，按宽度硬换行，与 `cursor_position` 使用同一
    /// 换行算法。渲染、光标定位与鼠标选区映射共用这一份布局。
    pub fn visual_rows(&self, width: usize) -> Vec<String> {
        let width = width.max(1);
        let mut rows = vec![String::new()];
        let mut column = 0usize;
        for ch in self.text.chars() {
            let ch_width = UnicodeWidthChar::width(ch).unwrap_or(0);
            if ch == '\n' {
                rows.push(String::new());
                column = 0;
            } else if column + ch_width > width {
                rows.push(String::new());
                rows.last_mut().expect("row").push(ch);
                column = ch_width;
            } else {
                rows.last_mut().expect("row").push(ch);
                column += ch_width;
            }
        }
        rows
    }

    /// 视觉坐标 (row, col) 处的字符字节边界：指向该字符的起始位置，
    /// 列超出行尾时落到下一行首字符（或文本末尾），因此可直接当作
    /// 选区边界使用。
    pub fn char_index_at(&self, width: usize, row: usize, col: usize) -> usize {
        let width = width.max(1);
        let mut current_row = 0usize;
        let mut column = 0usize;
        for (index, ch) in self.text.char_indices() {
            let ch_width = UnicodeWidthChar::width(ch).unwrap_or(0);
            // 触发换行的字符本身就是新行的第一个字符，先算出它的
            // 显示位置再比较，否则首字符永远匹配不到目标行。
            let display_row = if ch != '\n' && column + ch_width > width {
                current_row + 1
            } else {
                current_row
            };
            let display_col = if display_row > current_row { 0 } else { column };
            if display_row == row && display_col >= col {
                return index;
            }
            if ch == '\n' {
                current_row += 1;
                column = 0;
            } else if column + ch_width > width {
                current_row += 1;
                column = ch_width;
            } else {
                column += ch_width;
            }
        }
        self.text.len()
    }

    /// 定位到指定视觉行 `target_row` 的 `target_col` 列；列超出该行长度时
    /// 钳制在该视觉行末尾（不会掉入下一行，且与 `cursor_position` 严格互逆）。
    fn char_index_on_visual_row(
        &self,
        width: usize,
        target_row: usize,
        target_col: usize,
    ) -> usize {
        let width = width.max(1);
        let mut current_row = 0usize;
        let mut column = 0usize;
        let mut row_end = self.text.len();
        let mut last_char_on_row: Option<usize> = None;
        for (index, ch) in self.text.char_indices() {
            let ch_width = UnicodeWidthChar::width(ch).unwrap_or(0);
            let display_row = if ch != '\n' && column + ch_width > width {
                current_row + 1
            } else {
                current_row
            };
            let display_col = if display_row > current_row { 0 } else { column };
            if display_row == target_row {
                if display_col >= target_col || ch == '\n' {
                    return index;
                }
                last_char_on_row = Some(index);
                row_end = index + ch.len_utf8();
            } else if display_row > target_row {
                // 软折行到下一行时，行末字节偏移 `row_end` 已属于下一行首字符；
                // 回退至该行末字符起始位置以确保光标仍归属 `target_row`。
                return last_char_on_row.unwrap_or(row_end);
            }
            if ch == '\n' {
                current_row += 1;
                column = 0;
            } else if column + ch_width > width {
                current_row += 1;
                column = ch_width;
            } else {
                column += ch_width;
            }
        }
        row_end
    }

    /// 光标移动到指定字节位置（单击输入框定位光标用）。
    pub fn set_cursor(&mut self, index: usize) {
        self.preferred_col = None;
        self.last_edit = EditGroup::None;
        self.cursor = index.min(self.text.len());
    }

    /// 删除字节区间 [start, end) 的文本并把光标移到 start，返回被删
    /// 除的内容（剪切选区用）。
    pub fn remove_range(&mut self, start: usize, end: usize) -> String {
        self.leave_history();
        if start < end {
            self.push_undo();
            self.last_edit = EditGroup::None;
            self.preferred_col = None;
        }
        let removed = self.text.drain(start..end).collect();
        self.generation = self.generation.wrapping_add(1);
        self.cursor = start;
        removed
    }

    fn leave_history(&mut self) {
        // 编辑即接管草稿所有权：浏览游标与待还原暂存一并作废（含被快照
        // 打断后的编辑，B8-R2）。
        self.history_index = None;
        self.draft = None;
    }
}

fn previous_boundary(text: &str, cursor: usize) -> usize {
    if cursor == 0 {
        return 0;
    }
    text[..cursor]
        .char_indices()
        .next_back()
        .map(|(index, _)| index)
        .unwrap_or(0)
}

fn next_boundary(text: &str, cursor: usize) -> usize {
    if cursor >= text.len() {
        return text.len();
    }
    text[cursor..]
        .char_indices()
        .nth(1)
        .map(|(index, _)| cursor + index)
        .unwrap_or(text.len())
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum CharClass {
    Whitespace,
    Word,
    Punct,
}

fn char_class(ch: char) -> CharClass {
    if ch.is_whitespace() {
        CharClass::Whitespace
    } else if ch.is_alphanumeric() || ch == '_' {
        CharClass::Word
    } else {
        CharClass::Punct
    }
}

fn word_left_boundary(text: &str, cursor: usize) -> usize {
    let mut chars = text[..cursor].char_indices().rev().peekable();
    while let Some(&(_, ch)) = chars.peek() {
        if char_class(ch) == CharClass::Whitespace {
            chars.next();
        } else {
            break;
        }
    }
    let Some(&(mut boundary, first)) = chars.peek() else {
        return 0;
    };
    let target = char_class(first);
    chars.next();
    for (idx, ch) in chars {
        if char_class(ch) != target {
            break;
        }
        boundary = idx;
    }
    boundary
}

fn word_right_boundary(text: &str, cursor: usize) -> usize {
    let mut chars = text[cursor..].char_indices().peekable();
    while let Some(&(_, ch)) = chars.peek() {
        if char_class(ch) == CharClass::Whitespace {
            chars.next();
        } else {
            break;
        }
    }
    let Some(&(_, first)) = chars.peek() else {
        return text.len();
    };
    let target = char_class(first);
    for (offset, ch) in chars {
        if char_class(ch) != target {
            return cursor + offset;
        }
    }
    text.len()
}

/// 把粘贴文本的行分隔归一为 `\n`：`\r\n` → 一个 `\n`；孤立 `\r`、
/// Unicode 行分隔符（U+2028）与段分隔符（U+2029）→ 一个 `\n`；其余
/// 字节原样保留。纯 `\n` 文本原样返回（无克隆路径不引入额外分配）。
pub(crate) fn normalize_pasted_newlines(text: &str) -> String {
    if !text.contains(['\r', '\u{2028}', '\u{2029}']) {
        return text.to_owned();
    }
    let mut normalized = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                normalized.push('\n');
            }
            '\u{2028}' | '\u{2029}' => normalized.push('\n'),
            other => normalized.push(other),
        }
    }
    normalized
}

#[cfg(test)]
mod rewind_navigation_tests {
    use super::InputBuffer;
    #[test]
    fn vertical_edit_moves_between_unicode_lines_without_changing_text() {
        let mut input = InputBuffer::new(Vec::new());
        input.insert_str("长行abc\n二\n终点");
        input.previous_line();
        input.insert_char('!');
        assert_eq!(input.text(), "长行abc\n二!\n终点");
        input.next_line();
        input.insert_char('?');
        assert_eq!(input.text(), "长行abc\n二!\n终点?");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supports_unicode_cursor_editing() {
        let mut input = InputBuffer::default();
        input.insert_str("你a好");
        input.left();
        input.backspace();
        assert_eq!(&input.text, "你好");
        input.home();
        input.delete();
        assert_eq!(&input.text, "好");
    }

    #[test]
    fn navigates_persisted_history_and_restores_draft() {
        let mut input = InputBuffer::new(vec!["one".into(), "two".into()]);
        input.insert_str("draft");
        input.history_previous();
        assert_eq!(&input.text, "two");
        input.history_previous();
        assert_eq!(&input.text, "one");
        input.history_next();
        assert_eq!(&input.text, "two");
        input.history_next();
        assert_eq!(&input.text, "draft");
    }

    /// ESC 栈式召回的回填序（2026-08-21 dogfood 修复）：召回是 LIFO
    ///（steer3 先回），回填按**发送顺序**排列且换行分隔——修复前是
    /// 追加在光标后且无分隔（"steer3steer2steer1" 一行）。用户在召回
    /// 后新敲的字排在最后（最新）。
    #[test]
    fn recalled_steering_lines_stack_in_send_order() {
        let mut input = InputBuffer::default();
        input.prepend_recalled_line("steer3");
        input.prepend_recalled_line("steer2");
        input.prepend_recalled_line("steer1");
        assert_eq!(&input.text, "steer1\nsteer2\nsteer3");
        // 召回后继续敲字：新内容在最后，不插队。
        input.end();
        input.insert_str(" plus more");
        assert_eq!(&input.text, "steer1\nsteer2\nsteer3 plus more");
        // 空输入的首次召回：原样填入、无多余换行。
        let mut fresh = InputBuffer::default();
        fresh.prepend_recalled_line("only");
        assert_eq!(&fresh.text, "only");
    }

    #[test]
    fn insert_newline_splits_lines_and_moves_cursor() {
        let mut input = InputBuffer::default();
        input.insert_str("ab");
        input.insert_newline();
        input.insert_str("cd");
        assert_eq!(&input.text, "ab\ncd");
        assert_eq!(input.line_count(10), 2);
        assert_eq!(input.cursor_position(10), (1, 2));
    }

    #[test]
    fn line_count_wraps_long_lines_and_counts_breaks() {
        let mut input = InputBuffer::default();
        input.insert_str("你好世界\nhi");
        assert_eq!(input.line_count(4), 3);
        assert_eq!(input.cursor_position(4), (2, 2));
    }

    #[test]
    fn visual_rows_match_the_cursor_wrap_algorithm() {
        let mut input = InputBuffer::default();
        input.insert_str("你好世界\nhi there");
        // 宽度 4：CJK 每行两个汉字，硬换行后从 "hi there" 继续按宽度断行。
        assert_eq!(
            input.visual_rows(4),
            vec![
                "你好".to_string(),
                "世界".to_string(),
                "hi t".to_string(),
                "here".to_string()
            ]
        );
        // 空输入仍然占一行
        assert_eq!(InputBuffer::default().visual_rows(4), vec![String::new()]);
    }

    #[test]
    fn char_index_at_maps_visual_positions_to_byte_boundaries() {
        let mut input = InputBuffer::default();
        input.insert_str("你好世界\nhi");
        // 行 1 列 0 → "世" 的字节起点（每个汉字 3 字节）
        assert_eq!(input.char_index_at(4, 1, 0), 6);
        // 行 1 列 2 → "界" 的起点（"世" 占据行 1 的列 0-2）
        assert_eq!(input.char_index_at(4, 1, 2), 9);
        // 列超过行尾 → 换行符位置
        assert_eq!(input.char_index_at(4, 1, 4), 12);
        // 超出末行 → 文本末尾
        assert_eq!(input.char_index_at(4, 9, 0), input.text.len());
    }

    #[test]
    fn remove_range_cuts_text_and_moves_cursor() {
        let mut input = InputBuffer::default();
        input.insert_str("hello world");
        let removed = input.remove_range(0, 5);
        assert_eq!(removed, "hello");
        assert_eq!(&input.text, " world");
        assert_eq!(input.cursor_position(20), (0, 0));
    }

    #[test]
    fn visual_up_down_preserves_preferred_column_and_signals_edges() {
        let mut input = InputBuffer::default();
        input.insert_str("123456\nab\n123456");
        // 光标在末行第 6 列；向上穿过短行 "ab" 时停在 "ab" 末尾，再向上恢复第 6 列。
        assert!(!input.move_down_visual(20));
        assert!(input.move_up_visual(20));
        assert_eq!(input.cursor_position(20), (1, 2));
        assert!(input.move_up_visual(20));
        assert_eq!(input.cursor_position(20), (0, 6));
        assert!(!input.move_up_visual(20));
        // 再向下仍记得 preferred_col=6。
        assert!(input.move_down_visual(20));
        assert_eq!(input.cursor_position(20), (1, 2));
        assert!(input.move_down_visual(20));
        assert_eq!(input.cursor_position(20), (2, 6));
    }

    #[test]
    fn line_start_end_word_motion_and_deletions_handle_ascii_and_cjk() {
        let mut input = InputBuffer::default();
        input.insert_str("first line\nhello 世界 foo");
        input.line_start();
        assert_eq!(input.cursor_position(40), (1, 0));
        input.move_word_right();
        assert_eq!(&input.text[..input.cursor()], "first line\nhello");
        input.move_word_right();
        assert_eq!(&input.text[..input.cursor()], "first line\nhello 世界");
        input.line_end();
        input.delete_word_back();
        assert_eq!(input.text(), "first line\nhello 世界 ");
        input.delete_to_line_start();
        assert_eq!(input.text(), "first line\n");
        input.home();
        input.delete_to_line_end();
        assert_eq!(input.text(), "\n");
        input.delete_to_line_end();
        assert_eq!(input.text(), "");
    }

    #[test]
    fn undo_and_redo_group_word_typing_and_restore_cursor() {
        let mut input = InputBuffer::default();
        for ch in "hello".chars() {
            input.insert_char(ch);
        }
        input.insert_char(' ');
        for ch in "world".chars() {
            input.insert_char(ch);
        }
        assert_eq!(input.text(), "hello world");
        assert!(input.undo());
        assert_eq!(input.text(), "hello ");
        assert!(input.undo());
        assert_eq!(input.text(), "hello");
        assert!(input.redo());
        assert_eq!(input.text(), "hello ");
        assert!(input.redo());
        assert_eq!(input.text(), "hello world");
        assert!(!input.redo());
    }

    #[test]
    fn retire_history_clears_undo_and_redo_across_session_switches() {
        // 方向一：在会话 A 删除草稿后切会话，撤销不得恢复 A 的原文。
        let mut undo_case = InputBuffer::default();
        undo_case.insert_str("session A secret draft");
        undo_case.delete_to_line_start();
        assert_eq!(undo_case.text(), "");
        undo_case.retire_history(vec!["session B committed".into()]);
        assert!(
            !undo_case.undo(),
            "retire_history must discard old session undo stack"
        );
        assert_eq!(undo_case.text(), "");

        // 方向二：在会话 A 撤销产生重做栈后切会话，重做不得重放 A 的编辑。
        let mut redo_case = InputBuffer::default();
        redo_case.insert_str("session A edit");
        assert!(redo_case.undo());
        assert_eq!(redo_case.text(), "");
        redo_case.retire_history(vec!["session B committed".into()]);
        assert!(
            !redo_case.redo(),
            "retire_history must discard old session redo stack"
        );
        assert_eq!(redo_case.text(), "");
    }

    #[test]
    fn visual_down_and_up_traverse_soft_wrapped_lines_without_sticking() {
        // 宽度 3 无显式换行："abcdef" 分成两视觉行 ("abc", "def")。
        let mut two_rows = InputBuffer::default();
        two_rows.insert_str("abcdef");
        two_rows.home();
        assert_eq!(two_rows.cursor_position(3), (0, 0));
        assert!(two_rows.move_down_visual(3));
        assert_eq!(two_rows.cursor(), 3);
        assert_eq!(
            two_rows.cursor_position(3),
            (1, 0),
            "first Down across soft wrap must land on row 1 col 0"
        );
        assert!(
            !two_rows.move_down_visual(3),
            "second Down from the final soft-wrapped row must exit downward instead of sticking"
        );
        assert_eq!(two_rows.cursor_position(3), (1, 0));

        // 宽度 3 三视觉行："abcdefghi"，连续 ↓ 穿过每一行且从末行末尾 ↑ 不卡边界。
        let mut three_rows = InputBuffer::default();
        three_rows.insert_str("abcdefghi");
        three_rows.home();
        assert!(three_rows.move_down_visual(3));
        assert_eq!(three_rows.cursor_position(3), (1, 0));
        assert!(three_rows.move_down_visual(3));
        assert_eq!(three_rows.cursor_position(3), (2, 0));
        assert!(!three_rows.move_down_visual(3));

        three_rows.end();
        assert_eq!(three_rows.cursor_position(3), (2, 3));
        assert!(three_rows.move_up_visual(3));
        assert_eq!(three_rows.cursor_position(3).0, 1);
        assert!(three_rows.move_up_visual(3));
        assert_eq!(three_rows.cursor_position(3).0, 0);
        assert!(!three_rows.move_up_visual(3));
    }
}
