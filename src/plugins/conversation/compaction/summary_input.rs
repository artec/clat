//! Replay the effective request before the final directive; split losslessly only when necessary.
use super::summary::SummaryRun;
use super::*;

impl SummaryRun<'_> {
    pub(super) fn summarize_context(
        &mut self,
        region: &[ModelItem],
        active: bool,
        system: &str,
        tools: &[crate::tool::ToolDefinition],
    ) -> Result<String, crate::i18n::PresentedText> {
        let mut items = region.to_vec();
        items.push(ModelItem::user_text(self.directive()));
        let prefix = (!system.is_empty()).then_some(system);
        let full_output = self.output();
        let fits = self.fits(&items, prefix, tools, full_output);
        self.bind_prefix(system, tools, fits)?;
        if fits || (self.output() < full_output && self.fits(&items, prefix, tools, self.output()))
        {
            return self.request_items(region.to_vec(), prefix, tools);
        }
        // Preserve actual visual parts in fallback instead of converting them into invented descriptions.
        if region
            .iter()
            .any(|item| crate::model::model_item_image_parts(item).next().is_some())
        {
            self.reserve_merge();
            return self.multimodal_chunks(region, system);
        }
        self.summarize(region, active)
    }
    fn multimodal_chunks(
        &mut self,
        region: &[ModelItem],
        system: &str,
    ) -> Result<String, crate::i18n::PresentedText> {
        let mut summaries = Vec::new();
        let mut batch = Vec::new();
        let mut tokens = 0;
        let mut batch_images = 0u64;
        let mut batch_bytes = 0u64;
        let tools = self.tools.clone();
        let system = (!system.is_empty()).then_some(system);
        for (index, item) in region.iter().enumerate() {
            if self.cancelled() {
                return Err(crate::i18n::UiMessage::new("compaction.cancelled").into());
            }
            for part in self.multimodal_parts(item, index)? {
                let (images, bytes, _) =
                    crate::model::image_projection_totals(std::slice::from_ref(&part));
                // 使用与 fits() 同源的模型配置估算，覆盖 DeepSeek 视觉计价与 preview_max_long_edge。
                let cost = self.estimate_item(&part);
                let exceeds_images = images > 0
                    && batch_images > 0
                    && (batch_images.saturating_add(images)
                        > crate::model::ImageProjectionBudget::MAX_REQUEST_IMAGES as u64
                        || batch_bytes.saturating_add(bytes)
                            > crate::model::ImageProjectionBudget::MAX_REQUEST_IMAGE_BYTES);
                if !batch.is_empty() && (tokens + cost > self.input_budget() || exceeds_images) {
                    summaries.push(self.request_items(
                        std::mem::take(&mut batch),
                        system,
                        &tools,
                    )?);
                    tokens = 0;
                    batch_images = 0;
                    batch_bytes = 0;
                }
                batch.push(part);
                tokens += cost;
                batch_images += images;
                batch_bytes = batch_bytes.saturating_add(bytes);
            }
        }
        if !batch.is_empty() {
            summaries.push(self.request_items(batch, system, &tools)?);
        }
        self.merge(summaries)
    }
    fn pack_image_groups(
        &self,
        images: Vec<crate::model::ContentPart>,
        min_text_reserve: usize,
    ) -> Result<Vec<Vec<crate::model::ContentPart>>, crate::i18n::PresentedText> {
        let max_images = crate::model::ImageProjectionBudget::MAX_REQUEST_IMAGES;
        let max_bytes = crate::model::ImageProjectionBudget::MAX_REQUEST_IMAGE_BYTES;
        let max_visual = self.input_budget().saturating_sub(min_text_reserve);
        let mut groups = Vec::new();
        let mut current = Vec::new();
        let mut current_bytes = 0u64;
        for image in images {
            let single = ModelItem::User {
                content: vec![image.clone()],
            };
            let (_, bytes, _) =
                crate::model::image_projection_totals(std::slice::from_ref(&single));
            let single_cost = self.estimate_item(&single);
            if bytes > max_bytes || single_cost > max_visual {
                return Err("summary images exceed model capacity".into());
            }
            if !current.is_empty() {
                let mut candidate = current.clone();
                candidate.push(image.clone());
                let cand_cost = self.estimate_item(&ModelItem::User { content: candidate });
                if current.len() >= max_images
                    || current_bytes.saturating_add(bytes) > max_bytes
                    || cand_cost > max_visual
                {
                    groups.push(std::mem::take(&mut current));
                    current_bytes = 0;
                }
            }
            current.push(image);
            current_bytes = current_bytes.saturating_add(bytes);
        }
        if !current.is_empty() {
            groups.push(current);
        }
        Ok(groups)
    }
    fn multimodal_parts(
        &self,
        item: &ModelItem,
        index: usize,
    ) -> Result<Vec<ModelItem>, crate::i18n::PresentedText> {
        let images: Vec<_> = crate::model::model_item_image_parts(item)
            .cloned()
            .collect();
        let origin = self.origins.get(&index);
        let min_reserve = chunks::min_fragment_budget(item, index, origin);
        let mut image_groups = self.pack_image_groups(images, min_reserve)?;
        let total_groups = image_groups.len();
        let mut first_group = if image_groups.is_empty() {
            Vec::new()
        } else {
            image_groups.remove(0)
        };
        let visual_cost = self.estimate_item(&ModelItem::User {
            content: first_group.clone(),
        });
        let budget = self
            .input_budget()
            .checked_sub(visual_cost)
            .filter(|n| *n >= min_reserve)
            .ok_or("summary images exceed model capacity")?;
        let mut parts: Vec<ModelItem> = chunks::fragments(item, index, budget, origin)?
            .into_iter()
            .map(|text| {
                let mut content = vec![crate::model::ContentPart::Text(text)];
                // 首组图片附着在首片文本上，保留单份视觉证据不重复、不丢失。
                content.append(&mut first_group);
                ModelItem::User { content }
            })
            .collect();
        for (offset, mut extra_group) in image_groups.into_iter().enumerate() {
            let label = chunks::image_group_label(item, index, origin, offset + 2, total_groups);
            let mut content = vec![crate::model::ContentPart::Text(label)];
            content.append(&mut extra_group);
            parts.push(ModelItem::User { content });
        }
        Ok(parts)
    }
    pub(super) fn request_items(
        &mut self,
        mut items: Vec<ModelItem>,
        system: Option<&str>,
        tools: &[crate::tool::ToolDefinition],
    ) -> Result<String, crate::i18n::PresentedText> {
        let mut output = self.output();
        let mut recovery_text = String::new();
        for recovery in 0..2 {
            if self.cancelled() {
                return Err(crate::i18n::UiMessage::new("compaction.cancelled").into());
            }
            let mut request_items = items.clone();
            request_items.push(ModelItem::user_text(self.directive()));
            if !self.fits(&request_items, system, tools, output) {
                return Err("summary request exceeds model capacity".into());
            }
            let response = self.stream_summary(system, &request_items, tools, output)?;
            if self.cancelled() {
                return Err(crate::i18n::UiMessage::new("compaction.cancelled").into());
            }
            if !response.tool_calls.is_empty() || response.finish_reason == FinishReason::ToolCalls
            {
                if recovery == 0 {
                    // INV-CP3（CP-C3）：请求本就零工具——工具调用是幻觉，
                    // 同源重试一次；再犯降级（degraded outcome），不产生
                    // 运行级硬错。
                    continue;
                }
                return Err(crate::i18n::UiMessage::new("compaction.summary_tool_call").into());
            }
            if let Some(answer) =
                self.accept(response, recovery, &mut recovery_text, &mut output)?
            {
                return Ok(answer);
            }
            if !recovery_text.is_empty() {
                items = vec![ModelItem::user_text(recovery_text.clone())];
            }
            let mut next = items.clone();
            next.push(ModelItem::user_text(self.directive()));
            output = self.available_generation(&next, system, tools, output);
            if output == 0 {
                return Err("summary request exceeds model capacity".into());
            }
        }
        Err("summary recovery exhausted".into())
    }
}
