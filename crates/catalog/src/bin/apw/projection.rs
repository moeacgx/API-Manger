use super::*;

// Bind target identity to the exact snapshot, with separate domains for each object kind.
fn target(batch: &str, kind: &str, id: &str, model: &str) -> String {
    format!(
        "apw_{}",
        hash(json!([batch, kind, id, model]).to_string().as_bytes())
    )
}

#[derive(Default, Serialize)]
pub(super) struct Projection {
    pub sites: Vec<Value>,
    pub groups: Vec<Value>,
    pub lines: Vec<Value>,
    pub quotes: Vec<Value>,
    pub facts: Vec<Value>,
    pub reused: usize,
    pub unresolved: usize,
}
impl Projection {
    pub fn summary(&self) -> Value {
        json!({"new_sites":self.sites.len(),"reused_sites":self.reused,"unresolved_channels":self.unresolved,"new_groups":self.groups.len(),"new_lines":self.lines.len(),"reviewed_quotes":self.quotes.len(),"receipts":self.facts.len()})
    }
}
impl Snapshot {
    pub(super) fn entries(&self) -> Result<BTreeMap<&str, String>> {
        let mut urls = BTreeMap::new();
        for c in &self.channels {
            if let Some(url) = &c.base_url {
                urls.insert(
                    c.id.as_str(),
                    normalize_entry(url).map_err(|_| "unsafe_url")?,
                );
            }
        }
        Ok(urls)
    }
    pub(super) fn project(
        &self,
        batch: &str,
        existing: &BTreeMap<String, String>,
        existing_groups: &BTreeMap<(String, String), String>,
        existing_lines: &BTreeMap<(String, String, String), String>,
        now: DateTime<Utc>,
    ) -> Result<Projection> {
        let mut out = Projection {
            reused: existing.len(),
            ..Default::default()
        };
        let mut urls = existing.clone();
        let mut targets = BTreeMap::new();
        let entries = self.entries()?;
        let mut channels = BTreeMap::new();
        let mut seen = BTreeSet::new();
        for (i, c) in self.channels.iter().enumerate() {
            channels.insert(&c.id, c);
            let Some(url) = entries.get(c.id.as_str()) else {
                out.unresolved += 1;
                continue;
            };
            let id = urls.entry(url.clone()).or_insert_with(|| {
                let id = target(batch, "site", url, "");
                let name: String = c.name.chars().take(200).collect();
                out.sites.push(json!({"id":id,"name":name,"entry_url":url}));
                id
            });
            let created = seen.insert(url) && !existing.contains_key(url);
            targets.insert(("channels", i), (id.clone(), created));
        }
        let confirms: BTreeMap<_, _> = self
            .group_confirmations
            .iter()
            .enumerate()
            .map(|(i, c)| (&c.group_rate_id, (i, c)))
            .collect();
        let mut groups = BTreeMap::new();
        for (i, g) in self.group_rates.iter().enumerate() {
            let Some(url) = entries.get(g.channel_id.as_str()) else {
                continue;
            };
            let stable = format!(
                "apw_{}",
                hash(
                    json!([self.source_instance, g.channel_id, g.id])
                        .to_string()
                        .as_bytes()
                )
            );
            let channel = channels[&g.channel_id];
            let upstream_key = g.id.clone();
            let existing_id = existing_groups.get(&(g.channel_id.clone(), upstream_key.clone()));
            let id = existing_id
                .cloned()
                .unwrap_or_else(|| target(batch, "group", &stable, ""));
            let created = existing_id.is_none();
            let name = format!("#{} {} · {}", channel.id, channel.name, g.name);
            let name: String = name.chars().take(80).collect();
            let mut row = json!({"id":id,"site_id":urls[url],"upstream_key":stable,"account_id":channel.id,"name":name,"category_key":null,"tags":[]});
            if created && let Some((j, c)) = confirms.get(&g.id) {
                row["category_key"] = json!(c.category_key);
                row["tags"] = json!(c.target_tag_keys);
                targets.insert(("group_confirmations", *j), (id.clone(), true));
            }
            groups.insert(&g.id, id.clone());
            targets.insert(("group_rates", i), (id.clone(), created));
            if created {
                out.groups.push(row);
            }
        }
        let reviews: BTreeMap<_, _> = self
            .quote_reviews
            .iter()
            .enumerate()
            .map(|(i, q)| ((&q.group_rate_id, &q.model_key), (i, q)))
            .collect();
        for (i, l) in self.model_links.iter().enumerate() {
            let Some(group) = groups.get(&l.group_rate_id) else {
                continue;
            };
            let rate = self
                .group_rates
                .iter()
                .find(|candidate| candidate.id == l.group_rate_id)
                .ok_or("model_link_group")?;
            let upstream_key = rate.id.clone();
            let id = existing_lines
                .get(&(
                    rate.channel_id.clone(),
                    upstream_key.clone(),
                    l.model_key.clone(),
                ))
                .cloned()
                .unwrap_or_else(|| target(batch, "line", group, &l.model_key));
            let created = !existing_lines.contains_key(&(
                rate.channel_id.clone(),
                upstream_key,
                l.model_key.clone(),
            ));
            if created {
                out.lines
                    .push(json!({"id":id,"group_id":group,"model_key":l.model_key}));
            }
            if let Some((j, q)) = reviews.get(&(&l.group_rate_id, &l.model_key)) {
                let quote_id = target(batch, "quote", &id, "");
                let mut quote = json!(q);
                quote["line_id"] = json!(id);
                quote["id"] = json!(quote_id);
                quote["rank_multiplier"] = json!(q.rank(now)?);
                out.quotes.push(quote);
                targets.insert(("quote_reviews", *j), (quote_id, true));
            }
            targets.insert(("model_links", i), (id, created));
        }
        let mut raw = json!(self);
        for name in json!(self.counts).as_object().unwrap().keys() {
            for (i, data) in raw[name].as_array_mut().unwrap().drain(..).enumerate() {
                let dest = targets.get(&(name.as_str(), i));
                let disposition = match dest {
                    Some((_, true)) => "created",
                    Some(_) => "reused",
                    None if matches!(
                        name.as_str(),
                        "channels"
                            | "group_rates"
                            | "model_links"
                            | "group_confirmations"
                            | "quote_reviews"
                    ) =>
                    {
                        "unresolved"
                    }
                    None => "archived",
                };
                out.facts.push(json!({"kind":name,"ordinal":i+1,"data":data,"target_id":dest.map(|x|&x.0),"disposition":disposition}));
            }
        }
        Ok(out)
    }
}
