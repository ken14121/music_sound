use mix_windows::Result;

/// `--名前 値`、`--名前`、位置引数だけの単純な解析
pub struct Args(Vec<Option<String>>);

impl Args {
    pub fn parse(args: impl Iterator<Item = String>) -> Result<Self> {
        Ok(Self(args.map(Some).collect()))
    }

    pub fn positional(&mut self) -> Option<String> {
        let next = self.0.iter_mut().find(|a| a.is_some())?;
        if next.as_deref().is_some_and(|a| a.starts_with("--")) {
            return None;
        }
        next.take()
    }

    pub fn flag(&mut self, name: &str) -> bool {
        self.take(name).is_some()
    }

    pub fn value(&mut self, name: &str) -> Result<Option<String>> {
        let Some(index) = self.take(name) else {
            return Ok(None);
        };
        self.0
            .get_mut(index + 1)
            .and_then(Option::take)
            .map(Some)
            .ok_or_else(|| format!("{name} の値がありません"))
    }

    pub fn number(&mut self, name: &str) -> Result<Option<f64>> {
        self.value(name)?
            .map(|v| {
                v.parse()
                    .map_err(|_| format!("{name} は数値で指定してください: {v}"))
            })
            .transpose()
    }

    /// 打ち間違いを見逃さないよう、残った引数はエラーにする。
    pub fn finish(self) -> Result<()> {
        match self.0.into_iter().flatten().next() {
            Some(rest) => Err(format!("分からない引数です: {rest}")),
            None => Ok(()),
        }
    }

    fn take(&mut self, name: &str) -> Option<usize> {
        let index = self.0.iter().position(|a| a.as_deref() == Some(name))?;
        self.0[index] = None;
        Some(index)
    }
}
