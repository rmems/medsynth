# Offline request fixture

Frozen from the Nemotron entry in docs/teachers.md at 502bdf7 for the
recorded tile tests only. The production registry governs live use.

### Pin: `nemotron-3-ultra`

- **pin_id:** `nemotron-3-ultra`
- **provider:** `NVIDIA NIM (build.nvidia.com)`
- **route:** `NVIDIA NIM`
- **family:** `nvidia-nemotron`
- **variant:** `NVIDIA-Nemotron-3-Ultra-550B-A55B-NVFP4`
- **model_id:** `nvidia/nemotron-3-ultra-550b-a55b`
- **endpoint:** `https://integrate.api.nvidia.com/v1/chat/completions`
- **api_key_env:** `NVIDIA_API_KEY`
- **lane:** `teacher`
- **terms_document:** `NVIDIA Nemotron Open Model License`
- **terms_version:** `v. December 15, 2025`
- **terms_date:** `2025-12-15`
- **terms_url:** `https://www.nvidia.com/en-us/agreements/enterprise-software/nvidia-nemotron-open-model-license/`
- **terms_clause:** `Preamble: "NVIDIA does not claim ownership to any outputs generated using the Works or Derivative Works." §2 Grant of License: "perpetual, worldwide, non-exclusive, no-charge, royalty-free, irrevocable license to reproduce, prepare Derivative Works of, publicly display, publicly perform, sublicense, and distribute the Work and such Derivative Works in source or object form."`
- **permits_distillation:** `yes`
- **permits_synthetic_data:** `yes`
- **snapshot_date:** `2026-11-27`
- **notes:** `Nemotron 3 family, Ultra 550B A55B NVFP4 variant served directly by NVIDIA NIM. The license does not claim ownership of outputs and grants derivative-work rights, so outputs may be used to build synthetic training data. Price-gated for the pilot: run only through a free route; otherwise pinned but unrun.`
