//! Weight-loading diagnostics and golden-reference validation.
//!
//! `WeightDiagnostics` reports which expected tensor keys are present in each
//! model checkpoint. `Validator` compares runtime tensors against golden data
//! produced by the Python reference implementation.
//!
//! Golden tensor lookup order:
//! 1. `<golden_dir>/<component>/<name>.safetensors`
//! 2. `<golden_dir>/<component>.safetensors` (combined file)
//! 3. `<golden_dir>/<component>/<name>.json` (nested arrays)

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use candle_core::{DType, Device, Tensor};

/// Per-component summary of a checkpoint's tensor inventory.
#[derive(Debug, Clone)]
pub struct ComponentReport {
    /// Human-readable component name (for example `GPT`).
    pub name: String,
    /// Path of the inspected checkpoint.
    pub path: String,
    /// Total number of tensors found in the checkpoint.
    pub available_count: usize,
    /// Number of expected tensor keys.
    pub expected_count: usize,
    /// Expected keys that are present.
    pub found: Vec<String>,
    /// Expected keys that are absent.
    pub missing: Vec<String>,
}

/// Collects weight-loading diagnostics across all components of a model.
#[derive(Debug, Default)]
pub struct WeightDiagnostics {
    verbose: bool,
    reports: Vec<ComponentReport>,
}

impl WeightDiagnostics {
    /// Create a collector. Verbose mode prints found and missing keys.
    pub fn new(verbose: bool) -> Self {
        Self {
            verbose,
            reports: Vec::new(),
        }
    }

    /// Load a safetensors checkpoint and return its tensors.
    pub fn load_safetensors(
        &self,
        path: &Path,
        component: &str,
        device: &Device,
    ) -> Result<HashMap<String, Tensor>> {
        candle_core::safetensors::load(path, device).with_context(|| {
            format!(
                "failed to load {component} safetensors from {}",
                path.display()
            )
        })
    }

    /// Record which expected keys are present in a checkpoint.
    pub fn record_component(
        &mut self,
        component: &str,
        path: &str,
        available: Vec<String>,
        expected: HashSet<String>,
    ) {
        let available_set: HashSet<&str> = available.iter().map(String::as_str).collect();
        let mut found: Vec<String> = expected
            .iter()
            .filter(|key| available_set.contains(key.as_str()))
            .cloned()
            .collect();
        let mut missing: Vec<String> = expected
            .iter()
            .filter(|key| !available_set.contains(key.as_str()))
            .cloned()
            .collect();
        found.sort();
        missing.sort();
        self.reports.push(ComponentReport {
            name: component.to_string(),
            path: path.to_string(),
            available_count: available.len(),
            expected_count: expected.len(),
            found,
            missing,
        });
    }

    /// Reports recorded so far.
    pub fn reports(&self) -> &[ComponentReport] {
        &self.reports
    }

    /// Print the final weight-loading summary for every recorded component.
    pub fn print_final_summary(&self) {
        println!();
        println!("Weight loading summary");
        if self.reports.is_empty() {
            println!("  no checkpoints inspected");
            return;
        }
        for report in &self.reports {
            println!(
                "  {}: {}/{} expected tensors present, {} loaded from {}",
                report.name,
                report.found.len(),
                report.expected_count,
                report.available_count,
                report.path
            );
            if self.verbose {
                for key in &report.found {
                    println!("    + {key}");
                }
                for key in &report.missing {
                    println!("    - {key} (missing)");
                }
            } else if !report.missing.is_empty() {
                println!(
                    "    {} expected key(s) missing (enable verbose diagnostics for details)",
                    report.missing.len()
                );
            }
        }
    }
}

/// Tolerances and verbosity for golden-reference validation.
#[derive(Debug, Clone)]
pub struct ValidationConfig {
    /// Absolute tolerance.
    pub atol: f32,
    /// Relative tolerance applied to the golden value.
    pub rtol: f32,
    /// Print extra detail for each comparison.
    pub verbose: bool,
    /// Maximum number of differing elements reported per tensor.
    pub max_diffs: usize,
}

impl Default for ValidationConfig {
    fn default() -> Self {
        Self {
            atol: 1e-4,
            rtol: 1e-3,
            verbose: false,
            max_diffs: 10,
        }
    }
}

/// Outcome of a single golden comparison.
#[derive(Debug, Clone)]
pub struct ValidationResult {
    /// Component the tensor belongs to.
    pub component: String,
    /// Tensor name.
    pub name: String,
    /// Whether the comparison passed.
    pub passed: bool,
    /// Human-readable detail, including the first differing elements.
    pub message: String,
    /// Largest absolute difference observed, when numeric.
    pub max_abs_diff: Option<f32>,
    /// Number of elements outside tolerance.
    pub mismatches: usize,
    /// Number of compared elements.
    pub total: usize,
}

/// Compares runtime tensors against golden reference data.
#[derive(Debug)]
pub struct Validator {
    golden_dir: PathBuf,
    config: ValidationConfig,
    results: Vec<ValidationResult>,
}

struct TensorComparison {
    passed: bool,
    message: String,
    max_abs_diff: f32,
    mismatches: usize,
    total: usize,
}

impl Validator {
    /// Create a validator using the default tolerances.
    pub fn new(golden_dir: &Path) -> Self {
        Self::with_config(golden_dir, ValidationConfig::default())
    }

    /// Create a validator with explicit tolerances.
    pub fn with_config(golden_dir: &Path, config: ValidationConfig) -> Self {
        Self {
            golden_dir: golden_dir.to_path_buf(),
            config,
            results: Vec::new(),
        }
    }

    /// Recorded results in evaluation order.
    pub fn results(&self) -> &[ValidationResult] {
        &self.results
    }

    /// True when there is at least one result and every comparison passed.
    pub fn all_passed(&self) -> bool {
        !self.results.is_empty() && self.results.iter().all(|result| result.passed)
    }

    /// Compare an `i64` vector exactly against golden data.
    pub fn validate_i64(
        &mut self,
        name: &str,
        values: &[i64],
        component: &str,
    ) -> Result<()> {
        let golden = match self.load_golden_i64(component, name) {
            Ok(Some(golden)) => golden,
            Ok(None) => {
                self.push_missing(component, name);
                return Ok(());
            }
            Err(error) => {
                self.push_failure(
                    component,
                    name,
                    format!("failed to load golden data: {error:#}"),
                    None,
                    0,
                    0,
                );
                return Ok(());
            }
        };
        let mismatches = values
            .iter()
            .zip(golden.iter())
            .filter(|(actual, expected)| actual != expected)
            .count()
            + values.len().abs_diff(golden.len());
        if values.len() != golden.len() {
            self.push_failure(
                component,
                name,
                format!(
                    "length mismatch: actual={} golden={}",
                    values.len(),
                    golden.len()
                ),
                None,
                mismatches,
                values.len(),
            );
        } else if mismatches == 0 {
            self.push_success(
                component,
                name,
                format!("{} element(s) match exactly", values.len()),
                None,
                0,
                values.len(),
            );
        } else {
            let first: Vec<String> = values
                .iter()
                .zip(golden.iter())
                .enumerate()
                .filter(|(_, (actual, expected))| actual != expected)
                .take(self.config.max_diffs.max(1))
                .map(|(index, (actual, expected))| {
                    format!("[{index}] actual={actual} golden={expected}")
                })
                .collect();
            self.push_failure(
                component,
                name,
                format!(
                    "{mismatches}/{} element(s) differ: {}",
                    values.len(),
                    first.join(", ")
                ),
                None,
                mismatches,
                values.len(),
            );
        }
        if self.config.verbose {
            self.print_last();
        }
        Ok(())
    }

    /// Compare a tensor against golden data within the configured tolerances.
    pub fn validate_tensor(
        &mut self,
        name: &str,
        tensor: &Tensor,
        component: &str,
    ) -> Result<()> {
        let golden = match self.load_golden_tensor(component, name) {
            Ok(Some(golden)) => golden,
            Ok(None) => {
                self.push_missing(component, name);
                return Ok(());
            }
            Err(error) => {
                self.push_failure(
                    component,
                    name,
                    format!("failed to load golden data: {error:#}"),
                    None,
                    0,
                    0,
                );
                return Ok(());
            }
        };
        let actual_shape = tensor.dims().to_vec();
        let golden_shape = golden.dims().to_vec();
        if actual_shape != golden_shape {
            self.push_failure(
                component,
                name,
                format!(
                    "shape mismatch: actual={actual_shape:?} golden={golden_shape:?}"
                ),
                None,
                0,
                0,
            );
            return Ok(());
        }
        let comparison = compare_tensors(tensor, &golden, &self.config)?;
        let passed = comparison.passed;
        let result = ValidationResult {
            component: component.to_string(),
            name: name.to_string(),
            passed,
            message: comparison.message,
            max_abs_diff: Some(comparison.max_abs_diff),
            mismatches: comparison.mismatches,
            total: comparison.total,
        };
        if self.config.verbose {
            println!(
                "  [{}] {} {}/{}: {}",
                if passed { "PASS" } else { "FAIL" },
                result.name,
                result.component,
                result.total,
                result.message
            );
        }
        self.results.push(result);
        Ok(())
    }

    /// Print a compact summary of every recorded validation.
    pub fn print_summary(&self) {
        let passed = self.results.iter().filter(|result| result.passed).count();
        let failed = self.results.len().saturating_sub(passed);
        println!();
        println!("Validation summary");
        for result in &self.results {
            println!(
                "  [{}] {}/{}: {}",
                if result.passed { "PASS" } else { "FAIL" },
                result.component,
                result.name,
                result.message
            );
        }
        println!("  passed={passed} failed={failed}");
    }

    fn print_last(&self) {
        if let Some(result) = self.results.last() {
            println!(
                "  [{}] {}: {}",
                if result.passed { "PASS" } else { "FAIL" },
                result.name,
                result.message
            );
        }
    }

    fn push_missing(&mut self, component: &str, name: &str) {
        let candidates = self.candidate_description(component, name);
        self.push_failure(
            component,
            name,
            format!("golden data not found; looked for {candidates}"),
            None,
            0,
            0,
        );
    }

    fn push_success(
        &mut self,
        component: &str,
        name: &str,
        message: String,
        max_abs_diff: Option<f32>,
        mismatches: usize,
        total: usize,
    ) {
        self.push_failure_with_status(
            component, name, true, message, max_abs_diff, mismatches, total,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn push_failure(
        &mut self,
        component: &str,
        name: &str,
        message: String,
        max_abs_diff: Option<f32>,
        mismatches: usize,
        total: usize,
    ) {
        self.push_failure_with_status(
            component, name, false, message, max_abs_diff, mismatches, total,
        );
    }

    fn push_failure_with_status(
        &mut self,
        component: &str,
        name: &str,
        passed: bool,
        message: String,
        max_abs_diff: Option<f32>,
        mismatches: usize,
        total: usize,
    ) {
        if self.config.verbose {
            println!(
                "  [{}] {}: {}",
                if passed { "PASS" } else { "FAIL" },
                name,
                message
            );
        }
        self.results.push(ValidationResult {
            component: component.to_string(),
            name: name.to_string(),
            passed,
            message,
            max_abs_diff,
            mismatches,
            total,
        });
    }

    fn candidate_paths(&self, component: &str, name: &str, extension: &str) -> [PathBuf; 2] {
        [
            self.golden_dir
                .join(component)
                .join(format!("{name}.{extension}")),
            self.golden_dir.join(format!("{component}.{extension}")),
        ]
    }

    fn candidate_description(&self, component: &str, name: &str) -> String {
        self.candidate_paths(component, name, "safetensors")
            .iter()
            .chain(self.candidate_paths(component, name, "json").iter())
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn load_golden_tensor(&self, component: &str, name: &str) -> Result<Option<Tensor>> {
        for path in self.candidate_paths(component, name, "safetensors") {
            if path.is_file() {
                let tensors = candle_core::safetensors::load(&path, &Device::Cpu)
                    .with_context(|| format!("failed to read {}", path.display()))?;
                if let Some(tensor) = tensors.get(name) {
                    return Ok(Some(tensor.clone()));
                }
                if tensors.len() == 1 {
                    if let Some(tensor) = tensors.into_values().next() {
                        return Ok(Some(tensor));
                    }
                }
                bail!(
                    "file {} does not contain tensor `{name}`",
                    path.display()
                );
            }
        }
        for path in self.candidate_paths(component, name, "json") {
            if path.is_file() {
                let raw = std::fs::read_to_string(&path)
                    .with_context(|| format!("failed to read {}", path.display()))?;
                let value: serde_json::Value = serde_json::from_str(&raw)
                    .with_context(|| format!("failed to parse {}", path.display()))?;
                return Ok(Some(tensor_from_json(&value, &path)?));
            }
        }
        Ok(None)
    }

    fn load_golden_i64(&self, component: &str, name: &str) -> Result<Option<Vec<i64>>> {
        if let Some(tensor) = self.load_golden_tensor(component, name)? {
            let dtype = tensor.dtype();
            let cast = if dtype == DType::I64 {
                tensor
            } else {
                tensor.to_dtype(DType::I64)?
            };
            let values = cast.flatten_all()?.to_vec1::<i64>()?;
            return Ok(Some(values));
        }
        Ok(None)
    }
}

fn compare_tensors(
    actual: &Tensor,
    golden: &Tensor,
    config: &ValidationConfig,
) -> Result<TensorComparison> {
    let actual_values = actual
        .flatten_all()?
        .to_dtype(DType::F32)?
        .to_device(&Device::Cpu)?
        .to_vec1::<f32>()?;
    let golden_values = golden
        .flatten_all()?
        .to_dtype(DType::F32)?
        .to_device(&Device::Cpu)?
        .to_vec1::<f32>()?;
    let mut mismatches = 0usize;
    let mut max_abs_diff = 0.0f32;
    let mut first_differences: Vec<String> = Vec::new();
    for (index, (actual, expected)) in actual_values.iter().zip(golden_values.iter()).enumerate() {
        let diff = (actual - expected).abs();
        if diff.is_finite() {
            max_abs_diff = max_abs_diff.max(diff);
        }
        let tolerance = config.atol + config.rtol * expected.abs();
        let close = actual == expected
            || (actual.is_nan() && expected.is_nan())
            || (actual.is_finite() && expected.is_finite() && diff <= tolerance);
        if !close {
            mismatches += 1;
            if first_differences.len() < config.max_diffs.max(1) {
                first_differences.push(format!(
                    "[{index}] actual={actual:.6e} golden={expected:.6e} abs_diff={diff:.3e}"
                ));
            }
        }
    }
    let total = actual_values.len();
    let passed = mismatches == 0;
    let message = if passed {
        format!(
            "{total} element(s) within tolerance atol={:.3e} rtol={:.3e}, max_abs_diff={max_abs_diff:.3e}",
            config.atol, config.rtol
        )
    } else {
        format!(
            "{mismatches}/{total} element(s) outside tolerance atol={:.3e} rtol={:.3e}, max_abs_diff={max_abs_diff:.3e}; first: {}",
            config.atol,
            config.rtol,
            first_differences.join(", ")
        )
    };
    Ok(TensorComparison {
        passed,
        message,
        max_abs_diff,
        mismatches,
        total,
    })
}

fn tensor_from_json(value: &serde_json::Value, path: &Path) -> Result<Tensor> {
    let mut shape = Vec::new();
    let mut current = value;
    while let Some(items) = current.as_array() {
        shape.push(items.len());
        if let Some(first) = items.first() {
            current = first;
        } else {
            break;
        }
    }
    let mut values = Vec::new();
    flatten_json_numbers(value, &mut values).with_context(|| {
        format!("expected a numeric JSON array in {}", path.display())
    })?;
    Tensor::from_vec(values, shape, &Device::Cpu)
        .with_context(|| format!("invalid tensor shape in {}", path.display()))
}

fn flatten_json_numbers(value: &serde_json::Value, out: &mut Vec<f32>) -> Result<()> {
    match value {
        serde_json::Value::Number(number) => {
            out.push(
                number
                    .as_f64()
                    .context("number is not representable as f64")? as f32,
            );
            Ok(())
        }
        serde_json::Value::Array(items) => {
            for item in items {
                flatten_json_numbers(item, out)?;
            }
            Ok(())
        }
        _ => bail!("expected a number or array of numbers"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weight_diagnostics_reports_found_and_missing_keys() {
        let mut diagnostics = WeightDiagnostics::new(false);
        let expected: HashSet<String> = ["a.weight", "b.weight", "c.bias"]
            .iter()
            .map(|key| key.to_string())
            .collect();
        diagnostics.record_component(
            "GPT",
            "model.safetensors",
            vec!["a.weight".to_string(), "c.bias".to_string(), "extra".to_string()],
            expected,
        );
        let report = &diagnostics.reports()[0];
        assert_eq!(report.available_count, 3);
        assert_eq!(report.expected_count, 3);
        assert_eq!(report.found, vec!["a.weight", "c.bias"]);
        assert_eq!(report.missing, vec!["b.weight"]);
    }

    #[test]
    fn load_safetensors_reads_all_tensors() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("checkpoint.safetensors");
        let mut tensors = HashMap::new();
        tensors.insert("a".to_string(), Tensor::from_vec(vec![1.0f32, 2.0], 2, &Device::Cpu)?);
        tensors.insert("b".to_string(), Tensor::from_vec(vec![3i64, 4], 2, &Device::Cpu)?);
        candle_core::safetensors::save(&tensors, &path)?;
        let diagnostics = WeightDiagnostics::new(false);
        let loaded = diagnostics.load_safetensors(&path, "Test", &Device::Cpu)?;
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded["a"].dims(), &[2]);
        Ok(())
    }

    #[test]
    fn validate_i64_from_json_passes_and_reports_differences() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let component_dir = dir.path().join("input");
        std::fs::create_dir_all(&component_dir)?;
        std::fs::write(component_dir.join("tokens.json"), "[1, 2, 3]")?;
        let mut validator = Validator::with_config(dir.path(), ValidationConfig::default());
        validator.validate_i64("tokens", &[1, 2, 3], "input")?;
        assert!(validator.all_passed());
        validator.validate_i64("tokens", &[1, 9, 3], "input")?;
        assert!(!validator.all_passed());
        let failed = validator.results().last().ok_or_else(|| anyhow::anyhow!("no result"))?;
        assert_eq!(failed.mismatches, 1);
        assert!(failed.message.contains("actual=9") || failed.message.contains("golden=9"));
        Ok(())
    }

    #[test]
    fn validate_tensor_matches_golden_safetensors() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let component_dir = dir.path().join("encoders");
        std::fs::create_dir_all(&component_dir)?;
        let golden = Tensor::from_vec(vec![1.0f32, 2.0, 3.0, 4.0], (2, 2), &Device::Cpu)?;
        golden.save_safetensors("emb", component_dir.join("emb.safetensors"))?;
        let mut validator = Validator::with_config(dir.path(), ValidationConfig::default());
        validator.validate_tensor("emb", &golden, "encoders")?;
        assert!(validator.all_passed());
        let different = Tensor::from_vec(vec![1.0f32, 2.0, 3.0, 5.0], (2, 2), &Device::Cpu)?;
        validator.validate_tensor("emb", &different, "encoders")?;
        assert!(!validator.all_passed());
        let failed = validator.results().last().ok_or_else(|| anyhow::anyhow!("no result"))?;
        assert_eq!(failed.mismatches, 1);
        assert_eq!(failed.total, 4);
        Ok(())
    }

    #[test]
    fn validate_tensor_rejects_shape_mismatch_and_missing_golden() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let component_dir = dir.path().join("gpt");
        std::fs::create_dir_all(&component_dir)?;
        let golden = Tensor::from_vec(vec![1.0f32, 2.0, 3.0, 4.0], (2, 2), &Device::Cpu)?;
        golden.save_safetensors("layer", component_dir.join("layer.safetensors"))?;
        let mut validator = Validator::new(dir.path());
        let wrong_shape = Tensor::from_vec(vec![1.0f32, 2.0, 3.0, 4.0], (4,), &Device::Cpu)?;
        validator.validate_tensor("layer", &wrong_shape, "gpt")?;
        validator.validate_tensor("absent", &golden, "gpt")?;
        assert_eq!(validator.results().len(), 2);
        assert!(validator.results().iter().all(|result| !result.passed));
        assert!(validator.results()[0].message.contains("shape mismatch"));
        assert!(validator.results()[1].message.contains("golden data not found"));
        assert!(!validator.all_passed());
        Ok(())
    }
}
