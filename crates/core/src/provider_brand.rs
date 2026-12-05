//! Whose mark a model wears: the maker of the model family when its name
//! says it (`claude-…` through OpenRouter is still Claude), else the
//! provider that serves it. Covers every provider Gentle Shell knows
//! (`KnownProvider` in `pi-ai`); an unknown one has no mark.

/// A model maker or provider with a logo of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Brand {
    Anthropic,
    OpenAi,
    Gemini,
    Vertex,
    Bedrock,
    Azure,
    Nvidia,
    DeepSeek,
    Copilot,
    Xai,
    Groq,
    Cerebras,
    OpenRouter,
    Vercel,
    Zai,
    Mistral,
    MiniMax,
    Kimi,
    HuggingFace,
    Fireworks,
    Together,
    Baseten,
    OpenCode,
    Meta,
    Cloudflare,
    Qwen,
    Xiaomi,
    Ling,
}

/// The maker a model id names (`claude-sonnet-5-5`, `gpt-6.2`,
/// `meta-llama/llama-4`), whoever serves it.
fn family(model: &str) -> Option<Brand> {
    let name = model.to_ascii_lowercase();
    let has = |part: &str| name.contains(part);
    let starts = |part: &str| name.starts_with(part);
    Some(if has("claude") {
        Brand::Anthropic
    } else if has("gpt") || has("codex") || starts("o1") || starts("o3") || starts("o4") {
        Brand::OpenAi
    } else if has("gemini") || has("gemma") {
        Brand::Gemini
    } else if has("grok") {
        Brand::Xai
    } else if has("deepseek") {
        Brand::DeepSeek
    } else if has("mistral")
        || has("codestral")
        || has("devstral")
        || has("magistral")
        || has("pixtral")
    {
        Brand::Mistral
    } else if has("qwen") || has("qwq") {
        Brand::Qwen
    } else if has("kimi") || has("moonshot") {
        Brand::Kimi
    } else if has("glm") {
        Brand::Zai
    } else if has("minimax") {
        Brand::MiniMax
    } else if has("llama") {
        Brand::Meta
    } else if has("nemotron") {
        Brand::Nvidia
    } else if has("mimo") {
        Brand::Xiaomi
    } else if starts("ling-") || starts("ring-") {
        Brand::Ling
    } else {
        return None;
    })
}

/// The provider an id names (`anthropic`, `zai-coding-cn`,
/// `qwen-token-plan-individual`).
fn provider(id: &str) -> Option<Brand> {
    let id = id.to_ascii_lowercase();
    let is = |name: &str| id == name || id.starts_with(&format!("{name}-"));
    Some(match () {
        _ if is("anthropic") => Brand::Anthropic,
        _ if id == "google-vertex" => Brand::Vertex,
        _ if is("google") => Brand::Gemini,
        _ if is("openai") => Brand::OpenAi,
        _ if is("amazon-bedrock") => Brand::Bedrock,
        _ if is("azure") => Brand::Azure,
        _ if is("nvidia") => Brand::Nvidia,
        _ if is("deepseek") => Brand::DeepSeek,
        _ if is("github-copilot") => Brand::Copilot,
        _ if is("xai") => Brand::Xai,
        _ if is("groq") => Brand::Groq,
        _ if is("cerebras") => Brand::Cerebras,
        _ if is("openrouter") => Brand::OpenRouter,
        _ if is("vercel-ai-gateway") => Brand::Vercel,
        _ if is("zai") => Brand::Zai,
        _ if is("mistral") => Brand::Mistral,
        _ if is("minimax") => Brand::MiniMax,
        _ if is("moonshotai") || is("kimi") => Brand::Kimi,
        _ if is("huggingface") => Brand::HuggingFace,
        _ if is("fireworks") => Brand::Fireworks,
        _ if is("together") => Brand::Together,
        _ if is("baseten") => Brand::Baseten,
        _ if is("opencode") => Brand::OpenCode,
        _ if is("meta") => Brand::Meta,
        _ if is("cloudflare") => Brand::Cloudflare,
        _ if is("qwen") => Brand::Qwen,
        _ if is("xiaomi") => Brand::Xiaomi,
        _ if is("ant-ling") => Brand::Ling,
        _ => return None,
    })
}

/// The mark for a model written as `provider/model` (or a bare model, or a
/// bare provider): the family its name says, else its provider.
pub fn of(model: &str) -> Option<Brand> {
    let model = model.trim();
    let (served_by, name) = model.split_once('/').unwrap_or(("", model));
    family(name)
        .or_else(|| family(served_by))
        .or_else(|| provider(served_by))
        .or_else(|| provider(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_family_wins_over_who_serves_it() {
        assert_eq!(
            of("openrouter/anthropic/claude-sonnet-5-5"),
            Some(Brand::Anthropic)
        );
        assert_eq!(of("github-copilot/gpt-6.2"), Some(Brand::OpenAi));
        assert_eq!(of("vercel-ai-gateway/xai/grok-5"), Some(Brand::Xai));
        assert_eq!(
            of("together/meta-llama/Llama-4-Maverick"),
            Some(Brand::Meta)
        );
        assert_eq!(of("claude-haiku-5-5"), Some(Brand::Anthropic));
    }

    #[test]
    fn an_unnamed_family_falls_back_to_the_provider() {
        assert_eq!(of("openrouter/auto"), Some(Brand::OpenRouter));
        assert_eq!(of("zai-coding-cn/some-model"), Some(Brand::Zai));
        assert_eq!(of("qwen-token-plan-individual-cn/x"), Some(Brand::Qwen));
        assert_eq!(of("xiaomi-token-plan-sgp/x"), Some(Brand::Xiaomi));
        assert_eq!(of("google-vertex/x"), Some(Brand::Vertex));
        assert_eq!(of("google/x"), Some(Brand::Gemini));
        assert_eq!(of("ant-ling/x"), Some(Brand::Ling));
        assert_eq!(of("anthropic"), Some(Brand::Anthropic));
    }

    #[test]
    fn an_unknown_provider_has_no_mark() {
        assert_eq!(of("radius/model-x"), None);
        assert_eq!(of(""), None);
    }
}
