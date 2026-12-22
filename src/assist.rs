//! Language-aware word suggestions.
//!
//! The completion popup is intentionally lightweight: it offers words from the
//! active language (keywords, tags, properties, builtins) plus identifiers that
//! already exist in the current document. No model, no network, no allocation
//! spikes while typing.
//!
//! The lexicons below are deliberately broad. They are plain static slices, so
//! they cost nothing at startup beyond the bytes in the binary, and they make
//! the popup useful long before the local AI has warmed up.

use crate::settings::Lang;
use crate::syntax::Language;
use crate::util;
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletionItem {
    pub text: String,
    /// Optional label for entries whose inserted text is not what the user
    /// typed, such as a Bootstrap snippet trigger.
    pub label: Option<String>,
    /// Short label shown on the right side of the popup row.
    pub detail: &'static str,
    /// Language words are rendered with an accent badge; document words use a
    /// quieter one.
    pub keyword: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WordContext {
    pub start: usize,
    pub prefix: String,
}

/// The word being typed immediately before `cursor` (character index).
/// Returns the character index where the word starts and the text itself.
pub fn word_at_cursor(text: &str, cursor: usize) -> Option<WordContext> {
    let cursor = cursor.min(text.chars().count());
    let byte = util::char_to_byte(text, cursor);
    if byte == 0 {
        return None;
    }
    let before = &text[..byte];
    let mut start_byte = byte;
    for (index, ch) in before.char_indices().rev() {
        if is_word_char(ch) {
            start_byte = index;
        } else {
            break;
        }
    }
    // CSS custom properties and vendor prefixes start with `-`; the dash is
    // part of the word, but we only replace the identifier that follows it.
    while let Some(ch) = text[start_byte..byte].chars().next() {
        if ch == '-' {
            start_byte += ch.len_utf8();
        } else {
            break;
        }
    }
    let prefix = &text[start_byte..byte];
    let first = prefix.chars().next()?;
    if !first.is_alphabetic() {
        return None;
    }
    Some(WordContext {
        start: util::byte_to_char(text, start_byte),
        prefix: prefix.to_owned(),
    })
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_' || ch == '$' || ch == '-'
}

/// Snippet trigger immediately before the caret. Unlike a word, snippet
/// triggers may contain `:` (for example `bs5:navbar`).
pub fn snippet_at_cursor(text: &str, cursor: usize) -> Option<WordContext> {
    let cursor = cursor.min(text.chars().count());
    let byte = util::char_to_byte(text, cursor);
    let before = &text[..byte];
    let mut start_byte = byte;
    for (index, ch) in before.char_indices().rev() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | ':') {
            start_byte = index;
        } else {
            break;
        }
    }
    let prefix = &text[start_byte..byte];
    if !is_snippet_prefix(prefix) {
        return None;
    }
    Some(WordContext {
        start: util::byte_to_char(text, start_byte),
        prefix: prefix.to_owned(),
    })
}

/// Text that looks like a workspace-relative path immediately before the
/// caret. It is intentionally conservative so ordinary prose does not turn
/// into a file picker.
pub fn path_at_cursor(text: &str, cursor: usize) -> Option<WordContext> {
    let cursor = cursor.min(text.chars().count());
    let byte = util::char_to_byte(text, cursor);
    let before = &text[..byte];
    let mut start_byte = byte;
    for (index, ch) in before.char_indices().rev() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '/' | '\\' | '_' | '-' | ' ') {
            if ch == ' ' && start_byte != byte {
                break;
            }
            if ch != ' ' {
                start_byte = index;
            }
        } else {
            break;
        }
    }
    let prefix = &text[start_byte..byte];
    if prefix.is_empty() || prefix.len() > 160 {
        return None;
    }
    let previous = text[..start_byte].chars().next_back();
    let contextual = matches!(previous, Some('"' | '\'' | '(' | '=' | '<' | '/' | '\\'))
        || prefix.contains('/')
        || prefix.contains('.')
        || prefix.starts_with("./");
    if !contextual {
        return None;
    }
    Some(WordContext {
        start: util::byte_to_char(text, start_byte),
        prefix: prefix.to_owned(),
    })
}

/// Families whose trigger may be typed without a colon (`bs5` shows the whole
/// page). Short names like `c` need the colon, or every word would match.
const BARE_SNIPPET_FAMILIES: &[&str] = &["html5", "tailwind", "bs5", "tw"];

/// Families that open a snippet only after a colon: `py:def`, `sql:join`.
const CODE_SNIPPET_FAMILIES: &[&str] = &[
    "c", "cpp", "cs", "dart", "go", "java", "js", "kt", "lua", "php", "py", "rb", "rs",
    "sh", "sql", "swift", "ts",
];

fn is_snippet_prefix(prefix: &str) -> bool {
    BARE_SNIPPET_FAMILIES
        .iter()
        .any(|family| prefix.starts_with(family))
        || CODE_SNIPPET_FAMILIES
            .iter()
            .any(|family| prefix.len() > family.len() && prefix.starts_with(family) && prefix[family.len()..].starts_with(':'))
}

/// True for a trigger such as `py:def`. Code bodies are inserted byte for byte:
/// the Portuguese replacements below are for HTML text, not for identifiers.
fn is_code_trigger(trigger: &str) -> bool {
    trigger
        .split_once(':')
        .is_some_and(|(family, _)| CODE_SNIPPET_FAMILIES.contains(&family))
}

pub fn snippet_completions(prefix: &str, limit: usize, lang: Lang) -> Vec<CompletionItem> {
    let mut items = Vec::new();
    for (trigger, body) in BOOTSTRAP_SNIPPETS
        .iter()
        .chain(TAILWIND_SNIPPETS)
        .chain(HTML5_SNIPPETS)
        .chain(CODE_SNIPPETS)
    {
        if trigger.starts_with(prefix) {
            items.push(CompletionItem {
                text: if is_code_trigger(trigger) {
                    (*body).to_owned()
                } else {
                    localize_snippet(body, lang)
                },
                label: Some(snippet_label(trigger, lang)),
                detail: if is_code_trigger(trigger) {
                    "code"
                } else if trigger.starts_with("tw") || trigger.starts_with("tailwind") {
                    "tailwind"
                } else if lang.is_pt() {
                    "trecho"
                } else {
                    "snippet"
                },
                keyword: false,
            });
        }
        if items.len() >= limit {
            break;
        }
    }
    items
}

fn snippet_label(trigger: &str, lang: Lang) -> String {
    if !lang.is_pt() {
        return trigger.to_owned();
    }
    let Some((prefix, name)) = trigger.split_once(':') else {
        return trigger.to_owned();
    };
    let translated = match name {
        "navbar" => "navegação",
        "card" => "cartão",
        "form" => "formulário",
        "modal" => "modal",
        "accordion" => "acordeão",
        "alert" => "alerta",
        "badge" => "selo",
        "breadcrumb" => "trilha",
        "button" => "botão",
        "button-group" => "grupo de botões",
        "carousel" => "carrossel",
        "collapse" => "recolher",
        "dropdown" => "menu suspenso",
        "list-group" => "lista",
        "tabs" => "abas",
        "offcanvas" => "painel lateral",
        "pagination" => "paginação",
        "progress" => "progresso",
        "spinner" => "carregando",
        "table" => "tabela",
        "toast" => "notificação",
        "tooltip" => "dica",
        "input-group" => "grupo de entrada",
        "floating-label" => "rótulo flutuante",
        "select" => "seleção",
        "checks" => "caixas de seleção",
        "range" => "intervalo",
        "validation" => "validação",
        "placeholder" => "esqueleto",
        "figure" => "figura",
        "ratio" => "proporção",
        "grid" => "grade",
        "hero" => "destaque",
        "sidebar" => "barra lateral",
        "footer" => "rodapé",
        "navbar-offcanvas" => "navegação lateral",
        "button-loading" => "botão carregando",
        _ => name,
    };
    format!("{prefix}:{name} · {translated}")
}

fn localize_snippet(body: &str, lang: Lang) -> String {
    if !lang.is_pt() {
        return body.to_owned();
    }
    let body = body.replace("<html lang=\"en\">", "<html lang=\"pt-BR\">");
    body.replace("Card title", "Título do cartão")
        .replace("A short description for this card.", "Uma descrição curta para este cartão.")
        .replace("Submit", "Enviar")
        .replace("Email address", "Endereço de e-mail")
        .replace("Email", "E-mail")
        .replace("Username", "Nome de usuário")
        .replace("Name", "Nome")
        .replace("Home", "Início")
        .replace("About", "Sobre")
        .replace("Projects", "Projetos")
        .replace("Open", "Abrir")
        .replace("Close", "Fechar")
        .replace("Save changes", "Salvar alterações")
        .replace("Search", "Buscar")
        .replace("Loading…", "Carregando…")
        .replace("Choose a language", "Escolha um idioma")
        .replace("Enable notifications", "Ativar notificações")
        .replace("Privacy", "Privacidade")
        .replace("Volume", "Volume")
        .replace("Question one", "Pergunta um")
        .replace("Answer one.", "Resposta um.")
        .replace("Panel content.", "Conteúdo do painel.")
        .replace("Home content.", "Conteúdo inicial.")
        .replace("Profile content.", "Conteúdo do perfil.")
        .replace("A caption for the image.", "Legenda da imagem.")
        .replace("Build something bold", "Construa algo marcante")
        .replace("Get started", "Começar")
        .replace("A short, clear pitch for your project.", "Uma apresentação curta e clara do seu projeto.")
        .replace("Utility-first styling without leaving the document.", "Estilo utilitário sem sair do documento.")
        .replace("Hello, world!", "Olá, mundo!")
        .replace("Hello, Bootstrap 5!", "Olá, Bootstrap 5!")
        .replace("Hello, Tailwind!", "Olá, Tailwind!")
        .replace("This action cannot be undone.", "Esta ação não pode ser desfeita.")
        .replace("This change can be undone later.", "Esta alteração pode ser desfeita depois.")
        .replace("This change can be undone later", "Esta alteração pode ser desfeita depois")
        .replace("Review this setting before continuing.", "Revise esta configuração antes de continuar.")
        .replace("Create your first item to get started.", "Crie seu primeiro item para começar.")
        .replace("Your file is up to date.", "Seu arquivo está atualizado.")
        .replace("Nothing here yet", "Nada aqui ainda")
        .replace("Create item", "Criar item")
        .replace("Welcome back", "Bem-vindo de volta")
        .replace("Sign in to continue.", "Entre para continuar.")
        .replace("Sign in", "Entrar")
        .replace("Sign up", "Criar conta")
        .replace("Password", "Senha")
        .replace("Confirm action", "Confirmar ação")
        .replace("Dialog title", "Título do diálogo")
        .replace("Dialog content.", "Conteúdo do diálogo.")
        .replace("Changes saved", "Alterações salvas")
        .replace("Uploading", "Enviando")
        .replace("Revenue", "Receita")
        .replace("Users", "Usuários")
        .replace("Orders", "Pedidos")
        .replace("Uptime", "Tempo ativo")
        .replace("Last 30 days", "Últimos 30 dias")
        .replace("this month", "este mês")
        .replace("Create account", "Criar conta")
        .replace("New release", "Nova versão")
        .replace("Learn more", "Saiba mais")
        .replace("Get started", "Começar")
        .replace("Options", "Opções")
        .replace("Overview", "Visão geral")
        .replace("Activity", "Atividade")
        .replace("Projects", "Projetos")
        .replace("Docs", "Documentação")
        .replace("Pricing", "Preços")
        .replace("Starter", "Inicial")
        .replace("Pro", "Pró")
        .replace("Fast", "Rápido")
        .replace("Focused", "Focado")
        .replace("Local", "Local")
        .replace("Engineer", "Engenheira")
        .replace("Ada Lovelace", "Ada Lovelace")
        .replace("Heads up", "Atenção")
        .replace("Heads up:", "Atenção:")
        .replace("Delete", "Excluir")
        .replace("Edit", "Editar")
        .replace("Cancel", "Cancelar")
        .replace("Confirm", "Confirmar")
        .replace("Close", "Fechar")
        .replace("Open", "Abrir")
        .replace("Active", "Ativo")
        .replace("One", "Um")
        .replace("Two", "Dois")
        .replace("Three", "Três")
        .replace("Enable notifications", "Ativar notificações")
}

const HTML5_SNIPPETS: &[(&str, &str)] = &[(
    "html5",
    r##"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>New page</title>
  <style>
    *, *::before, *::after { box-sizing: border-box; }
    * { margin: 0; padding: 0; min-width: 0; }
    html { view-transition: auto; }
  </style>
</head>
<body>
  <main>
    <h1>Hello, world!</h1>
  </main>
</body>
</html>"##,
)];

const BOOTSTRAP_SNIPPETS: &[(&str, &str)] = &[
    (
        "bs5",
        r##"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>Bootstrap page</title>
  <style>*, *::before, *::after { box-sizing: border-box; } * { margin: 0; padding: 0; min-width: 0; } html { view-transition: auto; }</style>
  <link href="https://cdn.jsdelivr.net/npm/bootstrap@5.3.3/dist/css/bootstrap.min.css" rel="stylesheet">
</head>
<body>
  <main class="container py-5">
    <h1>Hello, Bootstrap 5!</h1>
  </main>
  <script src="https://cdn.jsdelivr.net/npm/bootstrap@5.3.3/dist/js/bootstrap.bundle.min.js"></script>
</body>
</html>"##,
    ),
    (
        "bs5:navbar",
        r##"<nav class="navbar navbar-expand-lg bg-body-tertiary">
  <div class="container">
    <a class="navbar-brand" href="#">Brand</a>
    <button class="navbar-toggler" type="button" data-bs-toggle="collapse" data-bs-target="#mainNav" aria-controls="mainNav" aria-expanded="false" aria-label="Toggle navigation">
      <span class="navbar-toggler-icon"></span>
    </button>
    <div class="collapse navbar-collapse" id="mainNav">
      <ul class="navbar-nav ms-auto">
        <li class="nav-item"><a class="nav-link active" href="#">Home</a></li>
        <li class="nav-item"><a class="nav-link" href="#">About</a></li>
      </ul>
    </div>
  </div>
</nav>"##,
    ),
    (
        "bs5:card",
        r##"<div class="card" style="width: 18rem;">
  <div class="card-body">
    <h5 class="card-title">Card title</h5>
    <p class="card-text">A short description for this card.</p>
    <a href="#" class="btn btn-primary">Open</a>
  </div>
</div>"##,
    ),
    (
        "bs5:form",
        r##"<form>
  <div class="mb-3">
    <label for="email" class="form-label">Email</label>
    <input type="email" class="form-control" id="email" placeholder="name@example.com">
  </div>
  <button type="submit" class="btn btn-primary">Submit</button>
</form>"##,
    ),
    (
        "bs5:modal",
        r##"<div class="modal fade" id="exampleModal" tabindex="-1" aria-hidden="true">
  <div class="modal-dialog">
    <div class="modal-content">
      <div class="modal-header"><h1 class="modal-title fs-5">Title</h1><button type="button" class="btn-close" data-bs-dismiss="modal"></button></div>
      <div class="modal-body">Content</div>
      <div class="modal-footer"><button type="button" class="btn btn-secondary" data-bs-dismiss="modal">Close</button></div>
    </div>
  </div>
</div>"##,
    ),
    (
        "bs5:accordion",
        r##"<div class="accordion" id="faqAccordion">
  <div class="accordion-item">
    <h2 class="accordion-header">
      <button class="accordion-button" type="button" data-bs-toggle="collapse" data-bs-target="#faqOne" aria-expanded="true">Question one</button>
    </h2>
    <div id="faqOne" class="accordion-collapse collapse show" data-bs-parent="#faqAccordion">
      <div class="accordion-body">Answer one.</div>
    </div>
  </div>
</div>"##,
    ),
    (
        "bs5:alert",
        r##"<div class="alert alert-primary alert-dismissible fade show" role="alert">
  A simple primary alert with <a href="#" class="alert-link">a link</a>.
  <button type="button" class="btn-close" data-bs-dismiss="alert" aria-label="Close"></button>
</div>"##,
    ),
    (
        "bs5:badge",
        r##"<h1>Example heading <span class="badge text-bg-secondary">New</span></h1>"##,
    ),
    (
        "bs5:breadcrumb",
        r##"<nav aria-label="breadcrumb">
  <ol class="breadcrumb">
    <li class="breadcrumb-item"><a href="#">Home</a></li>
    <li class="breadcrumb-item"><a href="#">Library</a></li>
    <li class="breadcrumb-item active" aria-current="page">Data</li>
  </ol>
</nav>"##,
    ),
    (
        "bs5:button",
        r##"<button type="button" class="btn btn-primary">Primary</button>
<button type="button" class="btn btn-outline-secondary">Outline</button>"##,
    ),
    (
        "bs5:button-group",
        r##"<div class="btn-group" role="group" aria-label="Basic example">
  <button type="button" class="btn btn-primary">Left</button>
  <button type="button" class="btn btn-primary">Middle</button>
  <button type="button" class="btn btn-primary">Right</button>
</div>"##,
    ),
    (
        "bs5:carousel",
        r##"<div id="heroCarousel" class="carousel slide" data-bs-ride="carousel">
  <div class="carousel-inner">
    <div class="carousel-item active"><img src="https://picsum.photos/1200/500" class="d-block w-100" alt="First slide"></div>
    <div class="carousel-item"><img src="https://picsum.photos/1200/501" class="d-block w-100" alt="Second slide"></div>
  </div>
  <button class="carousel-control-prev" type="button" data-bs-target="#heroCarousel" data-bs-slide="prev"><span class="carousel-control-prev-icon"></span></button>
  <button class="carousel-control-next" type="button" data-bs-target="#heroCarousel" data-bs-slide="next"><span class="carousel-control-next-icon"></span></button>
</div>"##,
    ),
    (
        "bs5:collapse",
        r##"<p><button class="btn btn-primary" data-bs-toggle="collapse" data-bs-target="#moreInfo">Toggle details</button></p>
<div class="collapse" id="moreInfo"><div class="card card-body">Hidden content.</div></div>"##,
    ),
    (
        "bs5:dropdown",
        r##"<div class="dropdown">
  <button class="btn btn-secondary dropdown-toggle" type="button" data-bs-toggle="dropdown">Actions</button>
  <ul class="dropdown-menu">
    <li><a class="dropdown-item" href="#">Edit</a></li>
    <li><a class="dropdown-item" href="#">Duplicate</a></li>
    <li><hr class="dropdown-divider"></li>
    <li><a class="dropdown-item text-danger" href="#">Delete</a></li>
  </ul>
</div>"##,
    ),
    (
        "bs5:list-group",
        r##"<ul class="list-group">
  <li class="list-group-item active">First item</li>
  <li class="list-group-item">Second item</li>
  <li class="list-group-item">Third item</li>
</ul>"##,
    ),
    (
        "bs5:tabs",
        r##"<ul class="nav nav-tabs" id="editorTabs" role="tablist">
  <li class="nav-item" role="presentation"><button class="nav-link active" data-bs-toggle="tab" data-bs-target="#tabOne" type="button">Home</button></li>
  <li class="nav-item" role="presentation"><button class="nav-link" data-bs-toggle="tab" data-bs-target="#tabTwo" type="button">Profile</button></li>
</ul>
<div class="tab-content border border-top-0 p-3">
  <div class="tab-pane fade show active" id="tabOne">Home content.</div>
  <div class="tab-pane fade" id="tabTwo">Profile content.</div>
</div>"##,
    ),
    (
        "bs5:offcanvas",
        r##"<button class="btn btn-primary" data-bs-toggle="offcanvas" data-bs-target="#sidePanel">Open panel</button>
<div class="offcanvas offcanvas-start" tabindex="-1" id="sidePanel">
  <div class="offcanvas-header"><h2 class="offcanvas-title">Menu</h2><button type="button" class="btn-close" data-bs-dismiss="offcanvas"></button></div>
  <div class="offcanvas-body">Panel content.</div>
</div>"##,
    ),
    (
        "bs5:pagination",
        r##"<nav aria-label="Page navigation">
  <ul class="pagination">
    <li class="page-item disabled"><a class="page-link" href="#">Previous</a></li>
    <li class="page-item active"><a class="page-link" href="#">1</a></li>
    <li class="page-item"><a class="page-link" href="#">2</a></li>
    <li class="page-item"><a class="page-link" href="#">Next</a></li>
  </ul>
</nav>"##,
    ),
    (
        "bs5:progress",
        r##"<div class="progress" role="progressbar" aria-label="Progress" aria-valuenow="65" aria-valuemin="0" aria-valuemax="100">
  <div class="progress-bar progress-bar-striped progress-bar-animated" style="width: 65%">65%</div>
</div>"##,
    ),
    (
        "bs5:spinner",
        r##"<div class="spinner-border text-primary" role="status"><span class="visually-hidden">Loading…</span></div>"##,
    ),
    (
        "bs5:table",
        r##"<div class="table-responsive">
  <table class="table table-striped table-hover align-middle">
    <thead><tr><th scope="col">#</th><th scope="col">Name</th><th scope="col">Status</th></tr></thead>
    <tbody><tr><th scope="row">1</th><td>Ada</td><td><span class="badge text-bg-success">Active</span></td></tr></tbody>
  </table>
</div>"##,
    ),
    (
        "bs5:toast",
        r##"<div class="toast-container position-fixed bottom-0 end-0 p-3">
  <div class="toast show" role="alert" aria-live="assertive" aria-atomic="true">
    <div class="toast-header"><strong class="me-auto">Kodemo</strong><small>now</small><button type="button" class="btn-close" data-bs-dismiss="toast"></button></div>
    <div class="toast-body">Saved successfully.</div>
  </div>
</div>"##,
    ),
    (
        "bs5:tooltip",
        r##"<button type="button" class="btn btn-secondary" data-bs-toggle="tooltip" data-bs-title="Tooltip text">Hover me</button>"##,
    ),
    (
        "bs5:input-group",
        r##"<div class="input-group mb-3">
  <span class="input-group-text">@</span>
  <input type="text" class="form-control" placeholder="Username">
  <button class="btn btn-outline-secondary" type="button">Search</button>
</div>"##,
    ),
    (
        "bs5:floating-label",
        r##"<div class="form-floating mb-3">
  <input type="email" class="form-control" id="floatingEmail" placeholder="name@example.com">
  <label for="floatingEmail">Email address</label>
</div>"##,
    ),
    (
        "bs5:select",
        r##"<select class="form-select" aria-label="Choose a language">
  <option selected>Choose a language</option>
  <option value="html">HTML</option>
  <option value="css">CSS</option>
  <option value="js">JavaScript</option>
</select>"##,
    ),
    (
        "bs5:checks",
        r##"<div class="form-check"><input class="form-check-input" type="checkbox" id="checkOne" checked><label class="form-check-label" for="checkOne">Check me</label></div>
<div class="form-check form-switch"><input class="form-check-input" type="checkbox" role="switch" id="switchOne"><label class="form-check-label" for="switchOne">Enable notifications</label></div>"##,
    ),
    (
        "bs5:range",
        r##"<label for="volume" class="form-label">Volume</label>
<input type="range" class="form-range" id="volume" min="0" max="100" value="50">"##,
    ),
    (
        "bs5:validation",
        r##"<form class="row g-3 needs-validation" novalidate>
  <div class="col-md-6">
    <label for="city" class="form-label">City</label>
    <input type="text" class="form-control" id="city" required>
    <div class="valid-feedback">Looks good.</div>
    <div class="invalid-feedback">Please provide a city.</div>
  </div>
  <div class="col-12"><button class="btn btn-primary" type="submit">Submit</button></div>
</form>"##,
    ),
    (
        "bs5:placeholder",
        r##"<div class="card" aria-hidden="true">
  <div class="card-body">
    <h5 class="card-title placeholder-glow"><span class="placeholder col-6"></span></h5>
    <p class="card-text placeholder-glow"><span class="placeholder col-7"></span> <span class="placeholder col-4"></span></p>
  </div>
</div>"##,
    ),
    (
        "bs5:figure",
        r##"<figure class="figure">
  <img src="https://picsum.photos/400/250" class="figure-img img-fluid rounded" alt="A placeholder">
  <figcaption class="figure-caption">A caption for the image.</figcaption>
</figure>"##,
    ),
    (
        "bs5:ratio",
        r##"<div class="ratio ratio-16x9">
  <iframe src="https://www.youtube.com/embed/dQw4w9WgXcQ" title="Video" allowfullscreen></iframe>
</div>"##,
    ),
    (
        "bs5:grid",
        r##"<div class="container text-center">
  <div class="row row-cols-1 row-cols-md-3 g-3">
    <div class="col"><div class="border rounded p-4">One</div></div>
    <div class="col"><div class="border rounded p-4">Two</div></div>
    <div class="col"><div class="border rounded p-4">Three</div></div>
  </div>
</div>"##,
    ),
    (
        "bs5:hero",
        r##"<section class="px-4 py-5 text-center bg-body-tertiary">
  <div class="container py-5">
    <h1 class="display-5 fw-bold">Build something bold</h1>
    <p class="lead mx-auto" style="max-width: 42rem;">A short, clear pitch for your project.</p>
    <a class="btn btn-primary btn-lg" href="#">Get started</a>
  </div>
</section>"##,
    ),
    (
        "bs5:sidebar",
        r##"<div class="d-flex flex-column flex-shrink-0 p-3 bg-body-tertiary" style="width: 260px; min-height: 100vh;">
  <a href="#" class="d-flex align-items-center mb-3 text-decoration-none"><span class="fs-5 fw-semibold">Kodemo</span></a>
  <hr>
  <ul class="nav nav-pills flex-column mb-auto">
    <li class="nav-item"><a href="#" class="nav-link active">Home</a></li>
    <li class="nav-item"><a href="#" class="nav-link text-body-emphasis">Projects</a></li>
  </ul>
</div>"##,
    ),
    (
        "bs5:footer",
        r##"<footer class="d-flex flex-wrap justify-content-between align-items-center py-3 my-4 border-top">
  <p class="col-md-4 mb-0 text-body-secondary">© 2026 Kodemo</p>
  <ul class="nav col-md-4 justify-content-end"><li class="nav-item"><a class="nav-link px-2" href="#">Privacy</a></li></ul>
</footer>"##,
    ),
    (
        "bs5:navbar-offcanvas",
        r##"<nav class="navbar bg-body-tertiary">
  <div class="container-fluid">
    <a class="navbar-brand" href="#">Kodemo</a>
    <button class="navbar-toggler" type="button" data-bs-toggle="offcanvas" data-bs-target="#navbarMenu" aria-controls="navbarMenu" aria-label="Toggle navigation">
      <span class="navbar-toggler-icon"></span>
    </button>
    <div class="offcanvas offcanvas-end" tabindex="-1" id="navbarMenu">
      <div class="offcanvas-header"><h5 class="offcanvas-title">Menu</h5><button type="button" class="btn-close" data-bs-dismiss="offcanvas"></button></div>
      <div class="offcanvas-body">
        <ul class="navbar-nav justify-content-end flex-grow-1 pe-3">
          <li class="nav-item"><a class="nav-link active" href="#">Home</a></li>
          <li class="nav-item"><a class="nav-link" href="#">About</a></li>
        </ul>
      </div>
    </div>
  </div>
</nav>"##,
    ),
    (
        "bs5:list",
        r##"<div class="list-group">
  <a href="#" class="list-group-item list-group-item-action active" aria-current="true">First item</a>
  <a href="#" class="list-group-item list-group-item-action">Second item</a>
  <a href="#" class="list-group-item list-group-item-action disabled" aria-disabled="true">Third item</a>
</div>"##,
    ),
    (
        "bs5:inline-form",
        r##"<form class="row row-cols-lg-auto g-3 align-items-center">
  <div class="col-12"><label class="visually-hidden" for="searchInline">Search</label><input type="search" class="form-control" id="searchInline" placeholder="Search"></div>
  <div class="col-12"><button type="submit" class="btn btn-primary">Search</button></div>
</form>"##,
    ),
    (
        "bs5:radio",
        r##"<div class="form-check"><input class="form-check-input" type="radio" name="plan" id="planFree" checked><label class="form-check-label" for="planFree">Free</label></div>
<div class="form-check"><input class="form-check-input" type="radio" name="plan" id="planPro"><label class="form-check-label" for="planPro">Pro</label></div>"##,
    ),
    (
        "bs5:file",
        r##"<div class="mb-3">
  <label for="projectFile" class="form-label">Upload a file</label>
  <input class="form-control" type="file" id="projectFile">
</div>"##,
    ),
    (
        "bs5:floating-textarea",
        r##"<div class="form-floating">
  <textarea class="form-control" placeholder="Leave a note here" id="note" style="height: 120px"></textarea>
  <label for="note">Your note</label>
</div>"##,
    ),
    (
        "bs5:popover",
        r##"<button type="button" class="btn btn-secondary" data-bs-toggle="popover" data-bs-title="Quick help" data-bs-content="Explain a feature right where it is needed.">Show popover</button>"##,
    ),
    (
        "bs5:sticky-header",
        r##"<header class="sticky-top py-3 bg-body border-bottom">
  <div class="container d-flex flex-wrap align-items-center justify-content-between">
    <a href="#" class="h5 mb-0 text-decoration-none">Kodemo</a>
    <nav class="nav"><a class="nav-link" href="#">Docs</a><a class="nav-link" href="#">Github</a></nav>
  </div>
</header>"##,
    ),
    (
        "bs5:button-loading",
        r##"<button class="btn btn-primary" type="button" disabled>
  <span class="spinner-border spinner-border-sm me-2" aria-hidden="true"></span>
  <span role="status">Loading…</span>
</button>"##,
    ),
    (
        "bs5:modal-form",
        r##"<div class="modal fade" id="editModal" tabindex="-1" aria-hidden="true">
  <div class="modal-dialog"><div class="modal-content">
    <form>
      <div class="modal-header"><h1 class="modal-title fs-5">Edit profile</h1><button type="button" class="btn-close" data-bs-dismiss="modal"></button></div>
      <div class="modal-body"><div class="mb-3"><label for="displayName" class="form-label">Name</label><input class="form-control" id="displayName" required></div></div>
      <div class="modal-footer"><button type="button" class="btn btn-secondary" data-bs-dismiss="modal">Close</button><button type="submit" class="btn btn-primary">Save changes</button></div>
    </form>
  </div></div>
</div>"##,
    ),
    (
        "bs5:timeline",
        r##"<ol class="list-group list-group-numbered">
  <li class="list-group-item d-flex justify-content-between align-items-start"><div class="ms-2 me-auto"><div class="fw-bold">Project created</div>Initial scaffold</div><span class="badge text-bg-primary rounded-pill">1</span></li>
  <li class="list-group-item d-flex justify-content-between align-items-start"><div class="ms-2 me-auto"><div class="fw-bold">First deploy</div>Published to production</div><span class="badge text-bg-primary rounded-pill">2</span></li>
</ol>"##,
    ),
    (
        "bs5:dashboard-card",
        r##"<div class="card"><div class="card-body d-flex align-items-center gap-3">
  <div class="rounded-circle bg-primary-subtle text-primary d-flex align-items-center justify-content-center" style="width: 46px; height: 46px">◆</div>
  <div><div class="text-body-secondary small">Monthly revenue</div><div class="fs-4 fw-semibold">€ 12,480</div></div>
</div></div>"##,
    ),
    (
        "bs5:search-bar",
        r##"<form class="d-flex" role="search">
  <input class="form-control me-2" type="search" placeholder="Search" aria-label="Search">
  <button class="btn btn-outline-primary" type="submit">Search</button>
</form>"##,
    ),
    (
        "bs5:card-grid",
        r##"<div class="row row-cols-1 row-cols-sm-2 row-cols-lg-3 g-3">
  <div class="col"><div class="card h-100"><div class="card-body"><h2 class="h6 card-title">Card title</h2><p class="card-text">A short description for this card.</p></div></div></div>
  <div class="col"><div class="card h-100"><div class="card-body"><h2 class="h6 card-title">Card title</h2><p class="card-text">A short description for this card.</p></div></div></div>
  <div class="col"><div class="card h-100"><div class="card-body"><h2 class="h6 card-title">Card title</h2><p class="card-text">A short description for this card.</p></div></div></div>
</div>"##,
    ),
    (
        "bs5:hero-split",
        r##"<section class="container py-5">
  <div class="row align-items-center g-5">
    <div class="col-lg-6"><h1 class="display-5 fw-bold">Build something bold</h1><p class="lead text-body-secondary">A short, clear pitch for your project.</p><a class="btn btn-primary btn-lg" href="#">Get started</a></div>
    <div class="col-lg-6"><div class="ratio ratio-4x3 bg-body-tertiary rounded-3"></div></div>
  </div>
</section>"##,
    ),
    (
        "bs5:stats",
        r##"<div class="row row-cols-2 row-cols-lg-4 g-3">
  <div class="col"><div class="card h-100"><div class="card-body"><div class="text-body-secondary small">Revenue</div><div class="fs-4 fw-semibold">$12,480</div></div></div></div>
  <div class="col"><div class="card h-100"><div class="card-body"><div class="text-body-secondary small">Users</div><div class="fs-4 fw-semibold">1,204</div></div></div></div>
  <div class="col"><div class="card h-100"><div class="card-body"><div class="text-body-secondary small">Orders</div><div class="fs-4 fw-semibold">318</div></div></div></div>
  <div class="col"><div class="card h-100"><div class="card-body"><div class="text-body-secondary small">Uptime</div><div class="fs-4 fw-semibold">99.98%</div></div></div></div>
</div>"##,
    ),
    (
        "bs5:signin",
        r##"<main class="d-flex align-items-center justify-content-center min-vh-100 bg-body-tertiary">
  <form class="card shadow-sm p-4" style="max-width: 380px; width: 100%">
    <h1 class="h4 mb-3">Sign in</h1>
    <div class="mb-3"><label for="signinEmail" class="form-label">Email</label><input id="signinEmail" type="email" class="form-control" required></div>
    <div class="mb-3"><label for="signinPassword" class="form-label">Password</label><input id="signinPassword" type="password" class="form-control" required></div>
    <button class="btn btn-primary w-100" type="submit">Sign in</button>
  </form>
</main>"##,
    ),
    (
        "bs5:faq",
        r##"<div class="accordion" id="faq">
  <div class="accordion-item">
    <h2 class="accordion-header"><button class="accordion-button" type="button" data-bs-toggle="collapse" data-bs-target="#faqOne">Question one</button></h2>
    <div id="faqOne" class="accordion-collapse collapse show" data-bs-parent="#faq"><div class="accordion-body">Answer one.</div></div>
  </div>
  <div class="accordion-item">
    <h2 class="accordion-header"><button class="accordion-button collapsed" type="button" data-bs-toggle="collapse" data-bs-target="#faqTwo">Question two</button></h2>
    <div id="faqTwo" class="accordion-collapse collapse" data-bs-parent="#faq"><div class="accordion-body">Answer two.</div></div>
  </div>
</div>"##,
    ),
    (
        "bs5:table-actions",
        r##"<div class="table-responsive">
  <table class="table table-hover align-middle">
    <thead><tr><th scope="col">Name</th><th scope="col">Status</th><th scope="col" class="text-end">Actions</th></tr></thead>
    <tbody>
      <tr><td>Ada Lovelace</td><td><span class="badge text-bg-success">Active</span></td><td class="text-end"><button class="btn btn-sm btn-outline-secondary">Edit</button> <button class="btn btn-sm btn-outline-danger">Delete</button></td></tr>
    </tbody>
  </table>
</div>"##,
    ),
    (
        "bs5:toast-stack",
        r##"<div class="toast-container position-fixed bottom-0 end-0 p-3">
  <div class="toast show" role="status" aria-live="polite">
    <div class="toast-header"><strong class="me-auto">Changes saved</strong><button type="button" class="btn-close" data-bs-dismiss="toast"></button></div>
    <div class="toast-body">Your file is up to date.</div>
  </div>
</div>"##,
    ),
    (
        "bs5:dashboard-layout",
        r##"<div class="d-flex min-vh-100">
  <aside class="bg-body-tertiary border-end p-3" style="width: 260px"><div class="fw-semibold">Kodemo</div><nav class="nav flex-column mt-3"><a class="nav-link active" href="#">Overview</a><a class="nav-link" href="#">Activity</a><a class="nav-link" href="#">Settings</a></nav></aside>
  <main class="flex-grow-1 p-4"><h1 class="h3">Overview</h1><div class="card mt-3"><div class="card-body">Panel content.</div></div></main>
</div>"##,
    ),
];

const TAILWIND_SNIPPETS: &[(&str, &str)] = &[
    (
        "tw",
        r##"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>Tailwind page</title>
  <style>*, *::before, *::after { box-sizing: border-box; } * { margin: 0; padding: 0; min-width: 0; } html { view-transition: auto; }</style>
  <script src="https://cdn.tailwindcss.com"></script>
</head>
<body class="bg-slate-950 text-slate-100 antialiased">
  <main class="mx-auto max-w-3xl px-6 py-16">
    <h1 class="text-4xl font-bold tracking-tight">Hello, Tailwind!</h1>
    <p class="mt-3 text-slate-400">Utility-first styling without leaving the document.</p>
  </main>
</body>
</html>"##,
    ),
    (
        "tw:button",
        r##"<button class="rounded-lg bg-indigo-500 px-4 py-2 font-medium text-white transition hover:bg-indigo-400 focus:outline-none focus:ring-2 focus:ring-indigo-400">Save changes</button>"##,
    ),
    (
        "tw:card",
        r##"<article class="max-w-sm rounded-2xl border border-slate-800 bg-slate-900 p-6 shadow-xl">
  <h2 class="text-lg font-semibold text-white">Card title</h2>
  <p class="mt-2 text-sm leading-6 text-slate-400">A short description for this card.</p>
</article>"##,
    ),
    (
        "tw:navbar-simple",
        r##"<nav class="sticky top-0 z-10 border-b border-slate-800 bg-slate-950/80 backdrop-blur">
  <div class="mx-auto flex max-w-5xl items-center justify-between px-6 py-4">
    <a href="#" class="font-semibold text-white">Brand</a>
    <div class="flex items-center gap-6 text-sm text-slate-300"><a href="#" class="hover:text-white">Docs</a><a href="#" class="hover:text-white">Pricing</a></div>
  </div>
</nav>"##,
    ),
    (
        "tw:hero-simple",
        r##"<section class="mx-auto max-w-4xl px-6 py-24 text-center">
  <span class="rounded-full bg-indigo-500/10 px-3 py-1 text-xs font-medium text-indigo-300">New release</span>
  <h1 class="mt-6 text-5xl font-bold tracking-tight text-white">Build something bold</h1>
  <p class="mx-auto mt-4 max-w-xl text-lg text-slate-400">A short, clear pitch for your project.</p>
  <a href="#" class="mt-8 inline-block rounded-lg bg-indigo-500 px-5 py-3 font-medium text-white hover:bg-indigo-400">Get started</a>
</section>"##,
    ),
    (
        "tw:alert-inline",
        r##"<div class="flex items-start gap-3 rounded-lg border border-amber-500/30 bg-amber-500/10 p-4 text-amber-200">
  <span class="font-semibold">Heads up:</span><p class="text-sm">This action cannot be undone.</p>
</div>"##,
    ),
    (
        "tw:badge",
        r##"<span class="inline-flex items-center rounded-full bg-emerald-500/15 px-2.5 py-0.5 text-xs font-medium text-emerald-300">Active</span>"##,
    ),
    (
        "tw:form-simple",
        r##"<form class="mx-auto max-w-md space-y-4">
  <div>
    <label for="tw-email" class="mb-1 block text-sm font-medium text-slate-300">Email</label>
    <input id="tw-email" type="email" class="w-full rounded-lg border border-slate-700 bg-slate-900 px-3 py-2 text-slate-100 placeholder:text-slate-500 focus:border-indigo-400 focus:outline-none" placeholder="name@example.com">
  </div>
  <button class="w-full rounded-lg bg-indigo-500 px-4 py-2 font-medium text-white hover:bg-indigo-400">Submit</button>
</form>"##,
    ),
    (
        "tw:modal-dialog",
        r##"<div class="fixed inset-0 z-50 flex items-center justify-center bg-slate-950/70 p-4">
  <div class="w-full max-w-md rounded-2xl border border-slate-800 bg-slate-900 p-6 shadow-2xl">
    <h2 class="text-lg font-semibold text-white">Dialog title</h2>
    <p class="mt-2 text-sm text-slate-400">Dialog content.</p>
    <div class="mt-6 flex justify-end gap-3"><button class="rounded-lg px-4 py-2 text-sm text-slate-300 hover:bg-slate-800">Cancel</button><button class="rounded-lg bg-indigo-500 px-4 py-2 text-sm font-medium text-white">Confirm</button></div>
  </div>
</div>"##,
    ),
    (
        "tw:grid",
        r##"<div class="grid gap-4 sm:grid-cols-2 lg:grid-cols-3">
  <div class="rounded-xl border border-slate-800 bg-slate-900 p-5">One</div>
  <div class="rounded-xl border border-slate-800 bg-slate-900 p-5">Two</div>
  <div class="rounded-xl border border-slate-800 bg-slate-900 p-5">Three</div>
</div>"##,
    ),
    (
        "tw:table-simple",
        r##"<div class="overflow-hidden rounded-xl border border-slate-800">
  <table class="w-full text-left text-sm">
    <thead class="bg-slate-900 text-slate-400"><tr><th class="px-4 py-3">Name</th><th class="px-4 py-3">Status</th></tr></thead>
    <tbody class="divide-y divide-slate-800"><tr><td class="px-4 py-3">Ada</td><td class="px-4 py-3 text-emerald-300">Active</td></tr></tbody>
  </table>
</div>"##,
    ),
    (
        "tw:dropdown",
        r##"<div class="relative inline-block">
  <button class="rounded-lg border border-slate-700 px-4 py-2 text-sm text-slate-200 hover:bg-slate-800">Options</button>
  <div class="absolute right-0 z-20 mt-2 w-44 rounded-lg border border-slate-700 bg-slate-900 p-1 shadow-xl">
    <a href="#" class="block rounded-md px-3 py-2 text-sm text-slate-300 hover:bg-slate-800">Edit</a>
    <a href="#" class="block rounded-md px-3 py-2 text-sm text-rose-300 hover:bg-slate-800">Delete</a>
  </div>
</div>"##,
    ),
    (
        "tw:tabs",
        r##"<div class="border-b border-slate-800">
  <nav class="flex gap-6 text-sm">
    <button class="border-b-2 border-indigo-400 pb-3 font-medium text-white">Overview</button>
    <button class="pb-3 text-slate-400 hover:text-white">Activity</button>
  </nav>
</div>"##,
    ),
    (
        "tw:sidebar",
        r##"<aside class="flex min-h-screen w-64 flex-col border-r border-slate-800 bg-slate-950 p-4">
  <a href="#" class="px-2 text-lg font-semibold text-white">Kodemo</a>
  <nav class="mt-6 space-y-1 text-sm">
    <a href="#" class="block rounded-lg bg-indigo-500/10 px-3 py-2 font-medium text-indigo-300">Home</a>
    <a href="#" class="block rounded-lg px-3 py-2 text-slate-400 hover:bg-slate-900 hover:text-white">Projects</a>
  </nav>
</aside>"##,
    ),
    (
        "tw:navbar",
        r##"<header class="sticky top-0 z-20 border-b border-slate-800/80 bg-slate-950/80 backdrop-blur">
  <nav class="mx-auto flex max-w-6xl items-center justify-between px-6 py-4">
    <a href="#" class="text-lg font-semibold tracking-tight text-white">Kodemo</a>
    <div class="flex items-center gap-6 text-sm text-slate-300">
      <a href="#" class="hover:text-white">Home</a><a href="#" class="hover:text-white">About</a>
      <a href="#" class="rounded-lg bg-indigo-500 px-4 py-2 font-medium text-white hover:bg-indigo-400">Open</a>
    </div>
  </nav>
</header>"##,
    ),
    (
        "tw:hero",
        r##"<section class="mx-auto flex max-w-4xl flex-col items-center px-6 py-24 text-center">
  <span class="rounded-full border border-indigo-400/30 bg-indigo-500/10 px-3 py-1 text-xs font-medium text-indigo-300">New release</span>
  <h1 class="mt-6 text-5xl font-bold tracking-tight text-white">Build something bold</h1>
  <p class="mt-4 max-w-xl text-lg text-slate-400">A short, clear pitch for your project.</p>
  <div class="mt-8 flex gap-3"><a href="#" class="rounded-xl bg-indigo-500 px-5 py-3 font-medium text-white">Get started</a><a href="#" class="rounded-xl border border-slate-700 px-5 py-3 text-slate-300">Learn more</a></div>
</section>"##,
    ),
    (
        "tw:form",
        r##"<form class="mx-auto max-w-md space-y-5 rounded-2xl border border-slate-800 bg-slate-900 p-6">
  <h2 class="text-xl font-semibold text-white">Create account</h2>
  <label class="block text-sm text-slate-300">Name<input type="text" class="mt-1 w-full rounded-lg border border-slate-700 bg-slate-950 px-3 py-2 text-white outline-none focus:border-indigo-400" required></label>
  <label class="block text-sm text-slate-300">Email<input type="email" class="mt-1 w-full rounded-lg border border-slate-700 bg-slate-950 px-3 py-2 text-white outline-none focus:border-indigo-400" required></label>
  <button class="w-full rounded-lg bg-indigo-500 px-4 py-2 font-medium text-white hover:bg-indigo-400">Submit</button>
</form>"##,
    ),
    (
        "tw:modal",
        r##"<div class="fixed inset-0 z-50 grid place-items-center bg-black/60 p-4">
  <div role="dialog" aria-modal="true" class="w-full max-w-md rounded-2xl border border-slate-800 bg-slate-900 p-6 shadow-2xl">
    <div class="flex items-start justify-between"><h2 class="text-lg font-semibold text-white">Confirm action</h2><button class="text-slate-400 hover:text-white">×</button></div>
    <p class="mt-2 text-sm text-slate-400">This change can be undone later.</p>
    <div class="mt-6 flex justify-end gap-3"><button class="rounded-lg px-4 py-2 text-slate-300 hover:bg-slate-800">Close</button><button class="rounded-lg bg-indigo-500 px-4 py-2 text-white">Open</button></div>
  </div>
</div>"##,
    ),
    (
        "tw:table",
        r##"<div class="overflow-hidden rounded-xl border border-slate-800">
  <table class="w-full text-left text-sm"><thead class="bg-slate-900 text-slate-400"><tr><th class="px-4 py-3">Name</th><th class="px-4 py-3">Status</th></tr></thead>
  <tbody class="divide-y divide-slate-800 text-slate-300"><tr><td class="px-4 py-3">Ada</td><td class="px-4 py-3"><span class="rounded-full bg-emerald-500/10 px-2 py-1 text-xs text-emerald-300">Active</span></td></tr></tbody></table>
</div>"##,
    ),
    (
        "tw:alert",
        r##"<div role="alert" class="flex items-start gap-3 rounded-xl border border-amber-400/30 bg-amber-400/10 p-4 text-sm text-amber-200"><span>!</span><div><b class="block font-semibold">Heads up</b>Review this setting before continuing.</div></div>"##,
    ),
    (
        "tw:pricing",
        r##"<div class="grid max-w-4xl gap-6 md:grid-cols-2">
  <article class="rounded-2xl border border-slate-800 bg-slate-900 p-6"><h2 class="font-semibold text-white">Starter</h2><p class="mt-2 text-3xl font-bold text-white">€0<span class="text-sm font-normal text-slate-400">/mo</span></p><a href="#" class="mt-6 block rounded-lg border border-slate-700 py-2 text-center text-sm text-slate-200">Get started</a></article>
  <article class="rounded-2xl border border-indigo-400/40 bg-indigo-500/10 p-6"><h2 class="font-semibold text-white">Pro</h2><p class="mt-2 text-3xl font-bold text-white">€12<span class="text-sm font-normal text-slate-400">/mo</span></p><a href="#" class="mt-6 block rounded-lg bg-indigo-500 py-2 text-center text-sm font-medium text-white">Get started</a></article>
</div>"##,
    ),
    (
        "tw:footer",
        r##"<footer class="border-t border-slate-800 py-8 text-sm text-slate-400"><div class="mx-auto flex max-w-6xl flex-wrap items-center justify-between gap-4 px-6"><p>© 2026 Kodemo</p><nav class="flex gap-5"><a href="#" class="hover:text-white">Privacy</a><a href="#" class="hover:text-white">Github</a></nav></div></footer>"##,
    ),
    (
        "tw:feature-grid",
        r##"<section class="mx-auto grid max-w-5xl gap-5 px-6 py-16 sm:grid-cols-2 lg:grid-cols-3">
  <article class="rounded-2xl border border-slate-800 bg-slate-900/60 p-5"><div class="text-2xl">◆</div><h2 class="mt-3 font-semibold text-white">Fast</h2><p class="mt-1 text-sm text-slate-400">Native rendering keeps the interface responsive.</p></article>
  <article class="rounded-2xl border border-slate-800 bg-slate-900/60 p-5"><div class="text-2xl">✦</div><h2 class="mt-3 font-semibold text-white">Focused</h2><p class="mt-1 text-sm text-slate-400">Only the tools you need, close at hand.</p></article>
  <article class="rounded-2xl border border-slate-800 bg-slate-900/60 p-5"><div class="text-2xl">◇</div><h2 class="mt-3 font-semibold text-white">Local</h2><p class="mt-1 text-sm text-slate-400">Your code never leaves the machine.</p></article>
</section>"##,
    ),
    (
        "tw:avatar",
        r##"<div class="flex items-center gap-3"><div class="grid h-10 w-10 place-items-center rounded-full bg-gradient-to-br from-indigo-400 to-sky-500 font-semibold text-white">A</div><div><p class="text-sm font-medium text-white">Ada Lovelace</p><p class="text-xs text-slate-400">Engineer</p></div></div>"##,
    ),
    (
        "tw:stats",
        r##"<section class="grid gap-4 sm:grid-cols-2 lg:grid-cols-4">
  <article class="rounded-xl border border-slate-800 bg-slate-900 p-5"><p class="text-sm text-slate-400">Revenue</p><p class="mt-2 text-2xl font-bold text-white">$12,480</p><p class="mt-1 text-xs text-emerald-300">+12% this month</p></article>
  <article class="rounded-xl border border-slate-800 bg-slate-900 p-5"><p class="text-sm text-slate-400">Users</p><p class="mt-2 text-2xl font-bold text-white">1,204</p><p class="mt-1 text-xs text-emerald-300">+8% this month</p></article>
  <article class="rounded-xl border border-slate-800 bg-slate-900 p-5"><p class="text-sm text-slate-400">Orders</p><p class="mt-2 text-2xl font-bold text-white">318</p><p class="mt-1 text-xs text-rose-300">-2% this month</p></article>
  <article class="rounded-xl border border-slate-800 bg-slate-900 p-5"><p class="text-sm text-slate-400">Uptime</p><p class="mt-2 text-2xl font-bold text-white">99.98%</p><p class="mt-1 text-xs text-slate-400">Last 30 days</p></article>
</section>"##,
    ),
    (
        "tw:toast",
        r##"<div class="fixed bottom-5 right-5 z-50 flex max-w-sm items-start gap-3 rounded-xl border border-slate-700 bg-slate-900 p-4 shadow-2xl">
  <span class="mt-0.5 grid h-6 w-6 place-items-center rounded-full bg-emerald-500/15 text-emerald-300">✓</span>
  <div class="min-w-0 flex-1"><p class="font-medium text-white">Changes saved</p><p class="mt-0.5 text-sm text-slate-400">Your file is up to date.</p></div>
  <button class="text-slate-500 hover:text-white" aria-label="Close">×</button>
</div>"##,
    ),
    (
        "tw:progress",
        r##"<div class="w-full max-w-sm">
  <div class="mb-2 flex justify-between text-sm"><span class="text-slate-300">Uploading</span><span class="text-slate-400">64%</span></div>
  <div class="h-2 overflow-hidden rounded-full bg-slate-800"><div class="h-full w-2/3 rounded-full bg-gradient-to-r from-indigo-500 to-sky-400"></div></div>
</div>"##,
    ),
    (
        "tw:breadcrumb",
        r##"<nav aria-label="Breadcrumb" class="flex items-center gap-2 text-sm text-slate-400">
  <a href="#" class="hover:text-white">Home</a><span>/</span><a href="#" class="hover:text-white">Library</a><span>/</span><span class="text-slate-200">Data</span>
</nav>"##,
    ),
    (
        "tw:empty",
        r##"<div class="grid place-items-center rounded-2xl border border-dashed border-slate-700 px-6 py-16 text-center">
  <div class="grid h-12 w-12 place-items-center rounded-full bg-slate-800 text-slate-400">◇</div>
  <h2 class="mt-4 font-semibold text-white">Nothing here yet</h2>
  <p class="mt-1 max-w-sm text-sm text-slate-400">Create your first item to get started.</p>
  <button class="mt-5 rounded-lg bg-indigo-500 px-4 py-2 text-sm font-medium text-white hover:bg-indigo-400">Create item</button>
</div>"##,
    ),
    (
        "tw:login",
        r##"<main class="grid min-h-screen place-items-center bg-slate-950 p-6">
  <form class="w-full max-w-sm rounded-2xl border border-slate-800 bg-slate-900 p-7 shadow-2xl">
    <h1 class="text-2xl font-bold text-white">Welcome back</h1>
    <p class="mt-1 text-sm text-slate-400">Sign in to continue.</p>
    <label class="mt-6 block text-sm text-slate-300">Email<input type="email" class="mt-1 w-full rounded-lg border border-slate-700 bg-slate-950 px-3 py-2 text-white outline-none focus:border-indigo-400" required></label>
    <label class="mt-4 block text-sm text-slate-300">Password<input type="password" class="mt-1 w-full rounded-lg border border-slate-700 bg-slate-950 px-3 py-2 text-white outline-none focus:border-indigo-400" required></label>
    <button class="mt-6 w-full rounded-lg bg-indigo-500 py-2.5 font-medium text-white hover:bg-indigo-400">Sign in</button>
  </form>
</main>"##,
    ),
    (
        "tw:toggle",
        r##"<label class="inline-flex cursor-pointer items-center gap-3">
  <input type="checkbox" class="peer sr-only">
  <span class="relative h-6 w-11 rounded-full bg-slate-700 transition peer-checked:bg-indigo-500 peer-focus-visible:ring-2 peer-focus-visible:ring-indigo-400 peer-checked:after:translate-x-5 after:absolute after:left-0.5 after:top-0.5 after:h-5 after:w-5 after:rounded-full after:bg-white after:transition"></span>
  <span class="text-sm text-slate-300">Enable notifications</span>
</label>"##,
    ),
    (
        "tw:search-bar",
        r##"<form class="flex items-center gap-2" role="search">
  <input type="search" placeholder="Search" aria-label="Search" class="w-full rounded-lg border border-slate-700 bg-slate-900 px-3 py-2 text-sm text-slate-100 placeholder:text-slate-500 focus:border-indigo-400 focus:outline-none">
  <button class="rounded-lg bg-indigo-500 px-4 py-2 text-sm font-medium text-white hover:bg-indigo-400">Search</button>
</form>"##,
    ),
    (
        "tw:card-grid",
        r##"<section class="grid gap-5 sm:grid-cols-2 lg:grid-cols-3">
  <article class="rounded-2xl border border-slate-800 bg-slate-900 p-5"><h2 class="font-semibold text-white">Card title</h2><p class="mt-2 text-sm text-slate-400">A short description for this card.</p></article>
  <article class="rounded-2xl border border-slate-800 bg-slate-900 p-5"><h2 class="font-semibold text-white">Card title</h2><p class="mt-2 text-sm text-slate-400">A short description for this card.</p></article>
  <article class="rounded-2xl border border-slate-800 bg-slate-900 p-5"><h2 class="font-semibold text-white">Card title</h2><p class="mt-2 text-sm text-slate-400">A short description for this card.</p></article>
</section>"##,
    ),
    (
        "tw:table-actions",
        r##"<div class="overflow-x-auto rounded-xl border border-slate-800">
  <table class="w-full text-left text-sm">
    <thead class="bg-slate-900 text-xs uppercase tracking-wide text-slate-400"><tr><th class="px-4 py-3">Name</th><th class="px-4 py-3">Status</th><th class="px-4 py-3 text-right">Actions</th></tr></thead>
    <tbody class="divide-y divide-slate-800">
      <tr><td class="px-4 py-3 text-slate-200">Ada Lovelace</td><td class="px-4 py-3"><span class="rounded-full bg-emerald-500/15 px-2 py-0.5 text-xs text-emerald-300">Active</span></td><td class="px-4 py-3 text-right"><button class="rounded-md border border-slate-700 px-2 py-1 text-xs text-slate-200 hover:bg-slate-800">Edit</button></td></tr>
    </tbody>
  </table>
</div>"##,
    ),
    (
        "tw:signup",
        r##"<main class="grid min-h-screen place-items-center bg-slate-950 p-6">
  <form class="w-full max-w-sm rounded-2xl border border-slate-800 bg-slate-900 p-7 shadow-2xl">
    <h1 class="text-2xl font-bold text-white">Create account</h1>
    <label class="mt-6 block text-sm text-slate-300">Name<input class="mt-1 w-full rounded-lg border border-slate-700 bg-slate-950 px-3 py-2 text-white outline-none focus:border-indigo-400" required></label>
    <label class="mt-4 block text-sm text-slate-300">Email<input type="email" class="mt-1 w-full rounded-lg border border-slate-700 bg-slate-950 px-3 py-2 text-white outline-none focus:border-indigo-400" required></label>
    <label class="mt-4 block text-sm text-slate-300">Password<input type="password" class="mt-1 w-full rounded-lg border border-slate-700 bg-slate-950 px-3 py-2 text-white outline-none focus:border-indigo-400" required></label>
    <button class="mt-6 w-full rounded-lg bg-indigo-500 py-2.5 font-medium text-white hover:bg-indigo-400">Sign up</button>
  </form>
</main>"##,
    ),
    (
        "tw:faq",
        r##"<section class="mx-auto max-w-2xl divide-y divide-slate-800">
  <details class="group py-4" open><summary class="cursor-pointer list-none font-medium text-white">Question one</summary><p class="mt-2 text-sm text-slate-400">Answer one.</p></details>
  <details class="group py-4"><summary class="cursor-pointer list-none font-medium text-white">Question two</summary><p class="mt-2 text-sm text-slate-400">Answer two.</p></details>
</section>"##,
    ),
    (
        "tw:testimonial",
        r##"<figure class="max-w-xl rounded-2xl border border-slate-800 bg-slate-900 p-6">
  <blockquote class="text-slate-200">The local model answered before I finished typing.</blockquote>
  <figcaption class="mt-4 flex items-center gap-3"><div class="grid h-9 w-9 place-items-center rounded-full bg-indigo-500/20 font-semibold text-indigo-300">A</div><div><p class="text-sm font-medium text-white">Ada Lovelace</p><p class="text-xs text-slate-400">Engineer</p></div></figcaption>
</figure>"##,
    ),
    (
        "tw:cta",
        r##"<section class="mx-auto max-w-4xl rounded-3xl border border-indigo-400/30 bg-indigo-500/10 px-8 py-12 text-center">
  <h2 class="text-3xl font-bold text-white">Get started</h2>
  <p class="mx-auto mt-3 max-w-md text-slate-300">A short, clear pitch for your project.</p>
  <a href="#" class="mt-6 inline-block rounded-lg bg-indigo-500 px-5 py-3 font-medium text-white hover:bg-indigo-400">Learn more</a>
</section>"##,
    ),
    (
        "tw:timeline",
        r##"<ol class="relative space-y-6 border-l border-slate-800 pl-6">
  <li><span class="absolute -left-[5px] mt-2 h-2.5 w-2.5 rounded-full bg-indigo-400"></span><p class="text-sm font-medium text-white">Project created</p><p class="text-xs text-slate-400">Initial scaffold</p></li>
  <li><span class="absolute -left-[5px] mt-2 h-2.5 w-2.5 rounded-full bg-emerald-400"></span><p class="text-sm font-medium text-white">First deploy</p><p class="text-xs text-slate-400">Published to production</p></li>
</ol>"##,
    ),
    (
        "tw:command-palette",
        r##"<div class="mx-auto w-full max-w-lg overflow-hidden rounded-xl border border-slate-700 bg-slate-900 shadow-2xl">
  <input type="search" placeholder="Search files  Ctrl+P" class="w-full border-b border-slate-800 bg-transparent px-4 py-3 text-sm text-slate-100 placeholder:text-slate-500 focus:outline-none">
  <ul class="max-h-72 overflow-y-auto p-2 text-sm">
    <li class="flex items-center justify-between rounded-md px-3 py-2 text-slate-200 hover:bg-slate-800">Open file<span class="text-xs text-slate-500">Enter</span></li>
    <li class="flex items-center justify-between rounded-md px-3 py-2 text-slate-200 hover:bg-slate-800">Toggle sidebar<span class="text-xs text-slate-500">Ctrl+B</span></li>
  </ul>
</div>"##,
    ),
    (
        "tw:empty-state",
        r##"<div class="grid place-items-center gap-3 rounded-2xl border border-dashed border-slate-700 px-6 py-14 text-center">
  <div class="grid h-11 w-11 place-items-center rounded-full bg-slate-800 text-slate-400">◇</div>
  <h2 class="font-semibold text-white">Nothing here yet</h2>
  <p class="max-w-sm text-sm text-slate-400">Create your first item to get started.</p>
</div>"##,
    ),
    (
        "tw:sticky-header",
        r##"<header class="sticky top-0 z-20 border-b border-slate-800 bg-slate-950/85 backdrop-blur">
  <div class="mx-auto flex max-w-6xl items-center justify-between px-6 py-3">
    <span class="font-semibold text-white">Kodemo</span>
    <nav class="flex items-center gap-4 text-sm text-slate-300"><a href="#" class="hover:text-white">Docs</a><a href="#" class="rounded-lg bg-indigo-500 px-3 py-1.5 font-medium text-white hover:bg-indigo-400">Open</a></nav>
  </div>
</header>"##,
    ),
];

/// Snippets for the language the file is written in. The trigger carries a
/// colon so it never collides with a word: `py:def`, `rs:fn`, `sql:join`.
/// Bodies stay short and are inserted exactly as written, so the Portuguese
/// label translation never touches code identifiers.
const CODE_SNIPPETS: &[(&str, &str)] = &[
    // JavaScript
    (
        "js:fetch",
        r##"async function load(url) {
  const response = await fetch(url);
  if (!response.ok) throw new Error(`HTTP ${response.status}`);
  return response.json();
}"##,
    ),
    (
        "js:dom",
        r##"const element = document.querySelector('#target');
element.addEventListener('click', (event) => {
  event.preventDefault();
  console.log(element.textContent);
});"##,
    ),
    (
        "js:debounce",
        r##"function debounce(fn, wait = 200) {
  let timer;
  return (...args) => {
    clearTimeout(timer);
    timer = setTimeout(() => fn(...args), wait);
  };
}"##,
    ),
    (
        "js:storage",
        r##"export function readSetting(key, fallback = null) {
  try {
    const raw = localStorage.getItem(`kodemo.${key}`);
    return raw === null ? fallback : JSON.parse(raw);
  } catch {
    return fallback;
  }
}"##,
    ),
    (
        "js:class",
        r##"export class Store {
  #items = new Map();

  get(key) {
    return this.#items.get(key);
  }

  set(key, value) {
    this.#items.set(key, value);
    return value;
  }
}"##,
    ),
    (
        "js:promise",
        r##"const result = await new Promise((resolve, reject) => {
  setTimeout(() => resolve('done'), 0);
});"##,
    ),
    // TypeScript
    (
        "ts:interface",
        r##"interface User {
  id: number;
  name: string;
  email?: string;
}"##,
    ),
    (
        "ts:type",
        r##"type Result<T> = { ok: true; value: T } | { ok: false; error: Error };"##,
    ),
    (
        "ts:async",
        r##"async function fetchUser(id: number): Promise<User> {
  const response = await fetch(`/api/users/${id}`);
  if (!response.ok) throw new Error(`HTTP ${response.status}`);
  return (await response.json()) as User;
}"##,
    ),
    (
        "ts:generic",
        r##"export function groupBy<T, K extends string>(items: T[], key: (item: T) => K): Record<K, T[]> {
  return items.reduce((groups, item) => {
    const name = key(item);
    (groups[name] ??= []).push(item);
    return groups;
  }, {} as Record<K, T[]>);
}"##,
    ),
    // Python
    (
        "py:def",
        r##"def name(argument: str) -> None:
    """Short summary."""
    print(argument)"##,
    ),
    (
        "py:main",
        r##"def main() -> int:
    print('Hello, world!')
    return 0


if __name__ == '__main__':
    raise SystemExit(main())"##,
    ),
    (
        "py:class",
        r##"class Item:
    def __init__(self, name: str, price: float) -> None:
        self.name = name
        self.price = price

    def __repr__(self) -> str:
        return f'Item({self.name!r}, {self.price!r})'"##,
    ),
    (
        "py:dataclass",
        r##"from dataclasses import dataclass


@dataclass
class User:
    id: int
    name: str
    email: str | None = None"##,
    ),
    (
        "py:try",
        r##"try:
    value = int(text)
except ValueError as error:
    print(f'Invalid number: {error}')
else:
    print(value)
finally:
    pass"##,
    ),
    (
        "py:read",
        r##"from pathlib import Path


def read_lines(path: str) -> list[str]:
    return Path(path).read_text(encoding='utf-8').splitlines()"##,
    ),
    (
        "py:context",
        r##"from contextlib import contextmanager


@contextmanager
def timer():
    started = time.perf_counter()
    try:
        yield
    finally:
        print(f'{time.perf_counter() - started:.3f}s')"##,
    ),
    (
        "py:async",
        r##"import asyncio


async def fetch_all(urls: list[str]) -> list[str]:
    async with aiohttp.ClientSession() as session:
        async with session.get(urls[0]) as response:
            return [await response.text()]"##,
    ),
    // Rust
    (
        "rs:fn",
        r##"fn name(argument: &str) -> String {
    argument.to_owned()
}"##,
    ),
    (
        "rs:main",
        r##"fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("Hello, world!");
    Ok(())
}"##,
    ),
    (
        "rs:struct",
        r##"#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub name: String,
    pub price: u64,
}"##,
    ),
    (
        "rs:impl",
        r##"impl Item {
    pub fn new(name: impl Into<String>, price: u64) -> Self {
        Self { name: name.into(), price }
    }
}"##,
    ),
    (
        "rs:enum",
        r##"#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Idle,
    Running,
    Done,
}"##,
    ),
    (
        "rs:test",
        r##"#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_works() {
        assert_eq!(2 + 2, 4);
    }
}"##,
    ),
    (
        "rs:match",
        r##"match value {
    Some(item) => println!("{item}"),
    None => println!("nothing"),
}"##,
    ),
    (
        "rs:result",
        r##"fn parse(text: &str) -> Result<u64, std::num::ParseIntError> {
    text.trim().parse::<u64>()
}"##,
    ),
    // Go
    (
        "go:main",
        r##"package main

import "fmt"

func main() {
	fmt.Println("Hello, world!")
}"##,
    ),
    (
        "go:func",
        r##"func Sum(values []int) int {
	total := 0
	for _, value := range values {
		total += value
	}
	return total
}"##,
    ),
    (
        "go:struct",
        r##"type Item struct {
	Name  string
	Price float64
}"##,
    ),
    (
        "go:err",
        r##"value, err := doWork()
if err != nil {
	return fmt.Errorf("do work: %w", err)
}"##,
    ),
    (
        "go:http",
        r##"http.HandleFunc("/health", func(w http.ResponseWriter, r *http.Request) {
	w.Header().Set("Content-Type", "application/json")
	fmt.Fprint(w, `{"ok":true}`)
})
log.Fatal(http.ListenAndServe(":8080", nil))"##,
    ),
    // Java
    (
        "java:class",
        r##"public class Item {
    private final String name;
    private final long price;

    public Item(String name, long price) {
        this.name = name;
        this.price = price;
    }
}"##,
    ),
    (
        "java:main",
        r##"public static void main(String[] args) {
    System.out.println("Hello, world!");
}"##,
    ),
    (
        "java:try",
        r##"try (var reader = Files.newBufferedReader(path)) {
    String line;
    while ((line = reader.readLine()) != null) {
        System.out.println(line);
    }
} catch (IOException error) {
    System.err.println(error.getMessage());
}"##,
    ),
    (
        "java:stream",
        r##"List<String> names = items.stream()
    .filter(item -> item.isActive())
    .map(Item::name)
    .sorted()
    .toList();"##,
    ),
    // C#
    (
        "cs:class",
        r##"public sealed class Item
{
    public required string Name { get; init; }
    public decimal Price { get; init; }
}"##,
    ),
    (
        "cs:main",
        r##"static void Main(string[] args)
{
    Console.WriteLine("Hello, world!");
}"##,
    ),
    (
        "cs:try",
        r##"try
{
    var text = File.ReadAllText(path);
    Console.WriteLine(text.Length);
}
catch (IOException error)
{
    Console.Error.WriteLine(error.Message);
}"##,
    ),
    // PHP
    (
        "php:class",
        r##"final class Item
{
    public function __construct(
        public readonly string $name,
        public readonly float $price,
    ) {}
}"##,
    ),
    (
        "php:function",
        r##"function total(array $values): float
{
    return array_sum($values);
}"##,
    ),
    (
        "php:pdo",
        r##"$pdo = new PDO('sqlite:' . __DIR__ . '/app.db', null, null, [
    PDO::ATTR_ERRMODE => PDO::ERRMODE_EXCEPTION,
]);
$rows = $pdo->query('SELECT id, name FROM items')->fetchAll(PDO::FETCH_ASSOC);"##,
    ),
    // SQL
    (
        "sql:select",
        r##"SELECT id, name, created_at
FROM items
WHERE active = 1
ORDER BY created_at DESC
LIMIT 20;"##,
    ),
    (
        "sql:join",
        r##"SELECT i.id, i.name, u.email
FROM items i
JOIN users u ON u.id = i.user_id
WHERE u.active = 1;"##,
    ),
    (
        "sql:insert",
        r##"INSERT INTO items (name, price, created_at)
VALUES (:name, :price, CURRENT_TIMESTAMP)
RETURNING id;"##,
    ),
    (
        "sql:update",
        r##"UPDATE items
SET name = :name, updated_at = CURRENT_TIMESTAMP
WHERE id = :id;"##,
    ),
    (
        "sql:create-table",
        r##"CREATE TABLE IF NOT EXISTS items (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    price REAL NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);"##,
    ),
    // Shell
    (
        "sh:loop",
        r##"for file in *.txt; do
    printf '%s\n' "$file"
done"##,
    ),
    (
        "sh:if",
        r##"if [ -f "$path" ]; then
    echo "found"
else
    echo "missing: $path" >&2
    exit 1
fi"##,
    ),
    (
        "sh:function",
        r##"log() {
    printf '[%s] %s\n' "$(date +%H:%M:%S)" "$*" >&2
}"##,
    ),
    (
        "sh:script",
        r##"#!/usr/bin/env bash
set -euo pipefail

main() {
    echo "Hello, world!"
}

main "$@""##,
    ),
    // Kotlin
    (
        "kt:fun",
        r##"fun total(values: List<Int>): Int = values.sum()"##,
    ),
    (
        "kt:class",
        r##"data class Item(
    val name: String,
    val price: Long,
)"##,
    ),
    (
        "kt:when",
        r##"when (state) {
    State.Idle -> println("idle")
    State.Running -> println("running")
    State.Done -> println("done")
}"##,
    ),
    // Swift
    (
        "swift:func",
        r##"func total(_ values: [Int]) -> Int {
    values.reduce(0, +)
}"##,
    ),
    (
        "swift:struct",
        r##"struct Item: Identifiable {
    let id = UUID()
    var name: String
    var price: Decimal
}"##,
    ),
    // Ruby
    (
        "rb:class",
        r##"class Item
  attr_reader :name, :price

  def initialize(name, price)
    @name = name
    @price = price
  end
end"##,
    ),
    (
        "rb:each",
        r##"items.each_with_index do |item, index|
  puts "#{index}: #{item.name}"
end"##,
    ),
    // Dart
    (
        "dart:main",
        r##"void main() {
  print('Hello, world!');
}"##,
    ),
    (
        "dart:class",
        r##"class Item {
  const Item({required this.name, required this.price});

  final String name;
  final double price;
}"##,
    ),
    // Lua
    (
        "lua:function",
        r##"local function total(values)
  local sum = 0
  for _, value in ipairs(values) do
    sum = sum + value
  end
  return sum
end"##,
    ),
    (
        "lua:loop",
        r##"for index, value in ipairs(items) do
  print(index, value)
end"##,
    ),
    // C and C++
    (
        "c:main",
        r##"#include <stdio.h>

int main(void) {
    printf("Hello, world!\n");
    return 0;
}"##,
    ),
    (
        "c:struct",
        r##"typedef struct {
    char name[64];
    double price;
} item_t;"##,
    ),
    (
        "cpp:main",
        r##"#include <iostream>

int main() {
    std::cout << "Hello, world!" << '\n';
    return 0;
}"##,
    ),
    (
        "cpp:class",
        r##"class Item {
public:
    explicit Item(std::string name, double price)
        : name_(std::move(name)), price_(price) {}

    const std::string& name() const { return name_; }
    double price() const { return price_; }

private:
    std::string name_;
    double price_;
};"##,
    ),
    (
        "cpp:vector",
        r##"std::vector<int> values;
values.reserve(16);
for (const auto& value : values) {
    std::cout << value << '\n';
}"##,
    ),
];

pub fn completions(
    language: Language,
    prefix: &str,
    text: &str,
    cursor: usize,
    limit: usize,
) -> Vec<CompletionItem> {
    if prefix.is_empty() || limit == 0 {
        return Vec::new();
    }
    let lower = prefix.to_lowercase();
    let case_sensitive = prefix.chars().any(|ch| ch.is_uppercase());
    let mut seen = HashSet::new();
    // (kind, match position, length, item). Kind: 0 document identifier,
    // 1 shell/build command, 2 language word.
    let mut items: Vec<(u8, usize, usize, CompletionItem)> = Vec::new();

    let matches = |word: &str| -> Option<usize> {
        if case_sensitive {
            if let Some(pos) = word.find(prefix) {
                return Some(if pos == 0 { 0 } else { pos + 1 });
            }
        } else {
            let haystack = word.to_lowercase();
            if let Some(pos) = haystack.find(&lower) {
                // Prefix hits always rank before mid-word hits.
                return Some(if pos == 0 { 0 } else { pos + 1 });
            }
        }
        None
    };

    // Identifiers from the open document are often more useful than generic
    // keywords, so give them the first rank.
    'doc: for word in document_words(text) {
        if word == prefix {
            continue;
        }
        let Some(position) = matches(word) else {
            continue;
        };
        if !seen.insert(word.to_owned()) {
            continue;
        }
        items.push((
            0,
            position,
            word.chars().count(),
            CompletionItem {
                text: word.to_owned(),
                label: None,
                detail: "document",
                keyword: false,
            },
        ));
        if items.len() >= limit * 8 {
            break 'doc;
        }
    }

    for slice in lexicon_slices(language) {
        for word in *slice {
            // Skip only the exact word being typed: a same-length match like
            // `Vec` for `vec` is a useful capitalisation fix.
            if *word == prefix {
                continue;
            }
            let Some(position) = matches(word) else {
                continue;
            };
            if !seen.insert((*word).to_owned()) {
                continue;
            }
            items.push((
                2,
                position,
                word.chars().count(),
                CompletionItem {
                    text: (*word).to_owned(),
                    label: None,
                    detail: "keyword",
                    keyword: true,
                },
            ));
        }
    }

    // Build, run and test commands are only offered on a fresh line, where
    // inserting a whole command is useful instead of replacing an identifier.
    let before: String = text.chars().take(cursor).collect();
    let line = before.rsplit('\n').next().unwrap_or_default();
    let stem = line.strip_suffix(prefix).unwrap_or(line);
    if stem.trim().is_empty() {
        for command in COMMANDS {
            let Some(position) = matches(command) else {
                continue;
            };
            if !seen.insert((*command).to_owned()) {
                continue;
            }
            items.push((
                1,
                position,
                0,
                CompletionItem {
                    text: (*command).to_owned(),
                    label: None,
                    detail: "command",
                    keyword: false,
                },
            ));
        }
    }

    // Prefix matches come before mid-word matches, then shorter words, then
    // document identifiers, commands and language words in that order. This
    // keeps the first row stable while the user types.
    items.sort_by(|a, b| {
        a.1.cmp(&b.1)
            .then_with(|| a.2.cmp(&b.2))
            .then_with(|| a.0.cmp(&b.0))
            .then_with(|| a.3.text.to_lowercase().cmp(&b.3.text.to_lowercase()))
    });
    items
        .into_iter()
        .take(limit)
        .map(|(_, _, _, item)| item)
        .collect()
}

fn document_words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|ch: char| !(ch.is_alphanumeric() || ch == '_' || ch == '$'))
        .filter(|word| {
            let mut chars = word.chars();
            let Some(first) = chars.next() else {
                return false;
            };
            first.is_alphabetic() && word.chars().count() >= 2 && word.len() <= 48
        })
}

const COMMON: &[&str] = &[
    "abstract", "add", "after", "alias", "all", "allow", "and", "any", "append", "apply",
    "argument", "args", "array", "as", "assert", "async", "attribute", "auto", "await", "base",
    "before", "begin", "bind", "body", "bool", "boolean", "break", "buffer", "build", "button",
    "byte", "cache", "call", "callback", "cancel", "case", "catch", "channel", "char", "check",
    "child", "class", "clear", "click", "client", "clone", "close", "code", "collection", "color",
    "column", "command", "comment", "commit", "compare", "compile", "component", "concat",
    "config", "connection", "console", "const", "constant", "constructor", "content", "context",
    "continue", "convert", "copy", "count", "create", "current", "cursor", "data", "database",
    "date", "debug", "decimal", "declare", "default", "define", "delay", "delete", "description",
    "destroy", "detail", "device", "directory", "disable", "display", "document", "domain",
    "done", "double", "driver", "dump", "duration", "dynamic", "each", "edit", "element",
    "else", "empty", "enable", "encode", "end", "entry", "enum", "env", "equal", "error",
    "event", "exception", "exists", "exit", "export", "extend", "extends", "external", "false",
    "fetch", "field", "file", "filter", "final", "find", "first", "flat", "float", "folder",
    "for", "foreach", "format", "from", "front", "function", "generate", "get", "global",
    "goto", "group", "handle", "handler", "hash", "head", "header", "height", "help", "hidden",
    "history", "hook", "host", "hover", "html", "http", "id", "identifier", "if", "image",
    "import", "in", "include", "index", "info", "init", "inline", "input", "insert", "instance",
    "int", "integer", "interface", "internal", "interval", "invalid", "is", "item", "iterate",
    "join", "json", "key", "keys", "keyword", "label", "last", "layout", "left", "length",
    "let", "level", "library", "license", "line", "link", "list", "listen", "load", "local",
    "lock", "log", "login", "loop", "main", "make", "map", "margin", "match", "max", "menu",
    "message", "method", "middleware", "min", "mode", "model", "modify", "module", "move",
    "name", "namespace", "native", "new", "next", "node", "none", "normal", "not", "null",
    "number", "object", "offset", "on", "open", "option", "options", "or", "order", "output",
    "override", "owner", "package", "page", "pair", "param", "params", "parent", "parse",
    "parser", "partition", "pass", "path", "pattern", "payload", "pending", "permission",
    "pointer", "pop", "port", "position", "post", "prefix", "prepend", "preview", "previous",
    "print", "private", "process", "promise", "property", "protected", "protocol", "public",
    "push", "query", "queue", "range", "read", "readme", "record", "reduce", "ref", "reference",
    "regex", "register", "remove", "render", "repeat", "replace", "reply", "request", "require",
    "reset", "resolve", "resource", "response", "result", "retry", "return", "reverse",
    "revision", "right", "role", "root", "route", "router", "row", "run", "sample", "save",
    "schedule", "schema", "scope", "screen", "script", "scroll", "search", "select", "self",
    "send", "sequence", "server", "service", "session", "set", "setting", "setup", "shared",
    "short", "show", "signal", "size", "slice", "sort", "source", "split", "stack", "start",
    "state", "static", "status", "step", "stop", "storage", "stream", "string", "struct",
    "style", "submit", "success", "sum", "super", "switch", "sync", "system", "table", "tag",
    "target", "task", "template", "test", "text", "then", "this", "thread", "throw", "time",
    "timeout", "timestamp", "title", "to", "token", "tooltip", "topic", "toString", "total",
    "transform", "tree", "trigger", "true", "try", "type", "typeof", "undefined", "unique",
    "unit", "update", "upload", "url", "use", "user", "util", "valid", "validate", "value",
    "values", "variable", "version", "view", "virtual", "visible", "void", "warning", "web",
    "weight", "while", "width", "window", "with", "work", "workspace", "wrap", "write", "yield",
    "zoom", "kodemo", "json", "config",
];

const HTML_TAGS: &[&str] = &[
    "a", "abbr", "address", "area", "article", "aside", "audio", "b", "base", "bdi", "bdo",
    "blockquote", "body", "br", "button", "canvas", "caption", "cite", "code", "col", "colgroup",
    "data", "datalist", "dd", "del", "details", "dfn", "dialog", "div", "dl", "dt", "em",
    "embed", "fieldset", "figcaption", "figure", "footer", "form", "h1", "h2", "h3", "h4", "h5",
    "h6", "head", "header", "hgroup", "hr", "html", "i", "iframe", "img", "input", "ins", "kbd",
    "label", "legend", "li", "link", "main", "map", "mark", "menu", "meta", "meter", "nav",
    "noscript", "object", "ol", "optgroup", "option", "output", "p", "picture", "pre", "progress",
    "q", "rp", "rt", "ruby", "s", "samp", "script", "section", "select", "slot", "small",
    "source", "span", "strong", "style", "sub", "summary", "sup", "table", "tbody", "td",
    "template", "textarea", "tfoot", "th", "thead", "time", "title", "tr", "track", "u", "ul",
    "var", "video", "wbr", "svg", "path", "circle", "rect", "line", "polygon", "polyline",
    "g", "defs", "use", "text", "tspan", "linearGradient", "radialGradient", "stop", "clipPath",
    "mask", "pattern", "foreignObject", "animate", "animateTransform", "filter", "feBlend",
    "feColorMatrix", "feGaussianBlur", "feOffset",
];

const HTML_ATTRS: &[&str] = &[
    "accept", "accept-charset", "accesskey", "action", "allow", "alt", "async", "autocomplete",
    "autofocus", "autoplay", "charset", "checked", "cite", "class", "cols", "colspan", "content",
    "contenteditable", "controls", "coords", "crossorigin", "data", "datetime", "decoding",
    "default", "defer", "dir", "dirname", "disabled", "download", "draggable", "enctype", "enterkeyhint",
    "for", "form", "formaction", "formenctype", "formmethod", "formnovalidate", "formtarget",
    "headers", "height", "hidden", "high", "href", "hreflang", "http-equiv", "id", "integrity",
    "ismap", "kind", "label", "lang", "list", "loading", "loop", "low", "max", "maxlength",
    "media", "method", "min", "minlength", "multiple", "muted", "name", "novalidate", "open",
    "optimum", "pattern", "placeholder", "playsinline", "poster", "preload", "readonly",
    "referrerpolicy", "rel", "required", "reversed", "role", "rows", "rowspan", "sandbox",
    "scope", "selected", "shape", "size", "sizes", "slot", "span", "spellcheck", "src", "srcset",
    "start", "step", "style", "tabindex", "target", "title", "translate", "type", "usemap",
    "value", "width", "wrap", "xmlns", "viewBox", "fill", "stroke", "stroke-width", "d",
    "cx", "cy", "r", "rx", "ry", "x", "y", "x1", "x2", "y1", "y2", "points", "transform",
    "aria-label", "aria-labelledby", "aria-describedby", "aria-hidden", "aria-live",
    "aria-expanded", "aria-controls", "aria-current", "aria-selected", "aria-checked",
    "aria-disabled", "aria-haspopup", "aria-pressed", "data-id", "data-name", "data-value",
    "data-target", "data-toggle", "data-role", "onclick", "onchange", "onsubmit", "oninput",
    "onkeydown", "onkeyup", "onkeypress", "onload", "onerror", "onmouseover", "onmouseout",
    "onfocus", "onblur", "onscroll", "onresize", "ondblclick", "oncontextmenu",
];

const CSS: &[&str] = &[
    "accent-color", "align-content", "align-items", "align-self", "all", "animation",
    "animation-delay", "animation-direction", "animation-duration", "animation-fill-mode",
    "animation-iteration-count", "animation-name", "animation-play-state",
    "animation-timing-function", "aspect-ratio", "backdrop-filter", "backface-visibility",
    "background", "background-attachment", "background-blend-mode", "background-clip",
    "background-color", "background-image", "background-origin", "background-position",
    "background-repeat", "background-size", "block-size", "border", "border-bottom",
    "border-bottom-color", "border-bottom-left-radius", "border-bottom-right-radius",
    "border-bottom-style", "border-bottom-width", "border-collapse", "border-color",
    "border-image", "border-left", "border-left-color", "border-left-style", "border-left-width",
    "border-radius", "border-right", "border-right-color", "border-spacing", "border-style",
    "border-top", "border-top-left-radius", "border-top-right-radius", "border-top-style",
    "border-top-width", "border-width", "bottom", "box-decoration-break", "box-shadow",
    "box-sizing", "break-after", "break-before", "break-inside", "caption-side", "caret-color",
    "clear", "clip", "clip-path", "color", "color-scheme", "column-count", "column-fill",
    "column-gap", "column-rule", "column-span", "column-width", "columns", "contain",
    "content", "content-visibility", "counter-increment", "counter-reset", "cursor",
    "direction", "display", "filter", "flex", "flex-basis", "flex-direction", "flex-flow",
    "flex-grow", "flex-shrink", "flex-wrap", "float", "font", "font-display", "font-family",
    "font-feature-settings", "font-size", "font-size-adjust", "font-stretch", "font-style",
    "font-variant", "font-weight", "gap", "grid", "grid-area", "grid-auto-columns",
    "grid-auto-flow", "grid-auto-rows", "grid-column", "grid-column-end", "grid-column-start",
    "grid-gap", "grid-row", "grid-row-end", "grid-row-start", "grid-template",
    "grid-template-areas", "grid-template-columns", "grid-template-rows", "height", "hyphens",
    "image-rendering", "inset", "isolation", "justify-content", "justify-items", "justify-self",
    "left", "letter-spacing", "line-break", "line-clamp", "line-height", "list-style",
    "list-style-image", "list-style-position", "list-style-type", "margin", "margin-bottom",
    "margin-left", "margin-right", "margin-top", "mask", "max-height", "max-width",
    "min-height", "min-width", "mix-blend-mode", "object-fit", "object-position", "opacity",
    "order", "orphans", "outline", "outline-color", "outline-offset", "outline-style",
    "outline-width", "overflow", "overflow-wrap", "overflow-x", "overflow-y", "overscroll-behavior",
    "padding", "padding-bottom", "padding-left", "padding-right", "padding-top", "page-break-after",
    "perspective", "place-content", "place-items", "place-self", "pointer-events", "position",
    "quotes", "resize", "right", "rotate", "row-gap", "scale", "scroll-behavior",
    "scroll-margin", "scroll-padding", "scroll-snap-align", "scroll-snap-type", "tab-size",
    "table-layout", "text-align", "text-decoration", "text-decoration-color",
    "text-decoration-line", "text-decoration-style", "text-emphasis", "text-indent",
    "text-overflow", "text-shadow", "text-transform", "text-wrap", "top", "touch-action",
    "transform", "transform-origin", "transform-style", "transition", "transition-delay",
    "transition-duration", "transition-property", "transition-timing-function", "translate",
    "unicode-bidi", "user-select", "vertical-align", "visibility", "white-space", "widows",
    "width", "will-change", "word-break", "word-spacing", "word-wrap", "writing-mode", "z-index",
    "absolute", "auto", "baseline", "block", "bold", "border-box", "both", "center", "column",
    "contain", "cover", "currentColor", "dashed", "dotted", "ease", "ease-in", "ease-in-out",
    "ease-out", "fixed", "flex", "flex-end", "flex-start", "grid", "hidden", "inherit",
    "initial", "inline", "inline-block", "inline-flex", "inline-grid", "italic", "justify",
    "left", "none", "normal", "nowrap", "pointer", "relative", "repeat", "revert", "row",
    "solid", "space-around", "space-between", "space-evenly", "sticky", "transparent",
    "underline", "unset", "uppercase", "visible", "wrap", "calc", "clamp", "min", "max", "var",
    "rgb", "rgba", "hsl", "hsla", "linear-gradient", "radial-gradient", "url", "hover", "focus",
    "active", "visited", "before", "after", "first-child", "last-child", "nth-child", "root",
    "media", "keyframes", "import", "supports", "font-face",
];

const JAVASCRIPT: &[&str] = &[
    "async", "await", "break", "case", "catch", "class", "const", "continue", "debugger",
    "default", "delete", "do", "else", "export", "extends", "finally", "for", "from", "function",
    "get", "if", "import", "in", "instanceof", "let", "new", "of", "return", "set", "static",
    "super", "switch", "this", "throw", "try", "typeof", "var", "void", "while", "with", "yield",
    "arguments", "Array", "ArrayBuffer", "BigInt", "Boolean", "Date", "Error", "EvalError",
    "Function", "Infinity", "JSON", "Map", "Math", "NaN", "Number", "Object", "Promise", "Proxy",
    "RangeError", "ReferenceError", "Reflect", "RegExp", "Set", "String", "Symbol", "SyntaxError",
    "TypeError", "URIError", "WeakMap", "WeakRef", "WeakSet", "Intl", "BigInt64Array",
    "Float32Array", "Float64Array", "Int8Array", "Int16Array", "Int32Array", "Uint8Array",
    "Uint8ClampedArray", "Uint16Array", "Uint32Array", "console", "document", "window",
    "globalThis", "navigator", "location", "history", "screen", "performance", "alert", "confirm",
    "prompt", "fetch", "setTimeout", "setInterval", "clearTimeout", "clearInterval",
    "requestAnimationFrame", "cancelAnimationFrame", "queueMicrotask", "structuredClone",
    "localStorage", "sessionStorage", "indexedDB", "customElements", "addEventListener",
    "removeEventListener", "dispatchEvent", "querySelector", "querySelectorAll", "getElementById",
    "getElementsByClassName", "getElementsByTagName", "createElement", "createTextNode",
    "appendChild", "removeChild", "replaceChild", "insertBefore", "append", "prepend", "remove",
    "cloneNode", "classList", "className", "textContent", "innerHTML", "innerText", "outerHTML",
    "dataset", "style", "value", "checked", "selected", "disabled", "preventDefault",
    "stopPropagation", "stopImmediatePropagation", "then", "catch", "finally", "resolve",
    "reject", "all", "allSettled", "race", "any", "forEach", "map", "filter", "reduce",
    "reduceRight", "find", "findIndex", "findLast", "some", "every", "includes", "indexOf",
    "lastIndexOf", "push", "pop", "shift", "unshift", "slice", "splice", "concat", "join",
    "reverse", "sort", "flat", "flatMap", "fill", "copyWithin", "entries", "keys", "values",
    "split", "trim", "trimStart", "trimEnd", "toLowerCase", "toUpperCase", "startsWith",
    "endsWith", "replace", "replaceAll", "match", "matchAll", "search", "substring", "substr",
    "charAt", "charCodeAt", "codePointAt", "padStart", "padEnd", "repeat", "normalize", "test",
    "exec", "stringify", "parse", "assign", "freeze", "seal", "create", "defineProperty",
    "defineProperties", "getOwnPropertyNames", "getPrototypeOf", "setPrototypeOf", "hasOwnProperty",
    "isArray", "from", "isInteger", "isNaN", "isFinite", "prototype", "constructor", "length",
    "bind", "call", "apply", "toString", "valueOf", "toFixed", "toPrecision", "toISOString",
    "toLocaleDateString", "toLocaleTimeString", "getTime", "getFullYear", "getMonth", "getDate",
    "getHours", "getMinutes", "getSeconds", "setTimeout", "clearTimeout", "module", "require",
    "process", "Buffer", "dirname", "filename", "exports", "default", "global", "encodeURI",
    "encodeURIComponent", "decodeURIComponent", "parseInt", "parseFloat", "isNaN", "isFinite",
    "atob", "btoa", "crypto", "randomUUID", "getRandomValues", "event", "target", "currentTarget",
    "key", "code", "clientX", "clientY", "offsetX", "offsetY", "pageX", "pageY", "button",
    "touches", "changedTouches", "files", "formData", "headers", "method", "mode", "credentials",
    "signal", "abort", "json", "text", "blob", "arrayBuffer", "ok", "status", "statusText",
];

const TYPESCRIPT: &[&str] = &[
    "any", "as", "asserts", "bigint", "boolean", "declare", "enum", "implements", "infer",
    "interface", "is", "keyof", "namespace", "never", "number", "object", "override", "readonly",
    "satisfies", "string", "symbol", "type", "undefined", "unique", "unknown", "void", "satisfies",
    "abstract", "private", "protected", "public", "static", "Partial", "Required", "Readonly",
    "Record", "Pick", "Omit", "Exclude", "Extract", "NonNullable", "Parameters", "ReturnType",
    "InstanceType", "ConstructorParameters", "Awaited", "ThisType", "Uppercase", "Lowercase",
    "Capitalize", "Uncapitalize", "Promise", "PromiseLike", "Array", "ReadonlyArray", "Map",
    "ReadonlyMap", "Set", "ReadonlySet", "WeakMap", "WeakSet", "Date", "RegExp", "Error",
    "Function", "Object", "String", "Number", "Boolean", "BigInt", "Symbol", "Iterable",
    "Iterator", "AsyncIterable", "Generator", "AsyncGenerator", "JSON", "Math", "Intl",
    "PropertyKey", "TemplateStringsArray", "Exclude", "Extract", "Omit", "NonNullable",
];

const PYTHON: &[&str] = &[
    "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del", "elif",
    "else", "except", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda",
    "match", "case", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while", "with",
    "yield", "None", "True", "False", "abs", "aiter", "all", "anext", "any", "ascii", "bin",
    "bool", "breakpoint", "bytearray", "bytes", "callable", "chr", "classmethod", "compile",
    "complex", "delattr", "dict", "dir", "divmod", "enumerate", "eval", "exec", "filter",
    "float", "format", "frozenset", "getattr", "globals", "hasattr", "hash", "help", "hex", "id",
    "input", "int", "isinstance", "issubclass", "iter", "len", "list", "locals", "map", "max",
    "memoryview", "min", "next", "object", "oct", "open", "ord", "pow", "print", "property",
    "range", "repr", "reversed", "round", "set", "setattr", "slice", "sorted", "staticmethod",
    "str", "sum", "super", "tuple", "type", "vars", "zip", "__init__", "__name__", "__main__",
    "__str__", "__repr__", "__len__", "__iter__", "__next__", "__enter__", "__exit__", "self",
    "cls", "Exception", "BaseException", "ArithmeticError", "AssertionError", "AttributeError",
    "ImportError", "ModuleNotFoundError", "IndexError", "KeyError", "NameError", "OSError",
    "FileNotFoundError", "PermissionError", "RuntimeError", "StopIteration", "TypeError",
    "ValueError", "ZeroDivisionError", "Warning", "DeprecationWarning", "collections",
    "defaultdict", "deque", "namedtuple", "OrderedDict", "Counter", "ChainMap", "dataclass",
    "field", "functools", "lru_cache", "partial", "reduce", "wraps", "itertools", "chain",
    "combinations", "permutations", "product", "groupby", "cycle", "islice", "pathlib", "Path",
    "PurePath", "os", "path", "sys", "argv", "exit", "stdin", "stdout", "stderr", "platform",
    "environ", "getenv", "json", "loads", "dumps", "load", "dump", "re", "compile", "search",
    "findall", "sub", "split", "match", "fullmatch", "escape", "math", "sqrt", "ceil", "floor",
    "pi", "inf", "nan", "sin", "cos", "tan", "log", "exp", "random", "randint", "choice",
    "shuffle", "time", "sleep", "perf_counter", "monotonic", "strftime", "strptime",
    "datetime", "date", "timedelta", "timezone", "typing", "Optional", "Union", "List", "Dict",
    "Tuple", "Set", "FrozenSet", "Any", "Callable", "Iterable", "Iterator", "Sequence",
    "Mapping", "MutableMapping", "TypeVar", "Generic", "Protocol", "Literal", "Final", "ClassVar",
    "cast", "get_type_hints", "asyncio", "run", "gather", "create_task", "sleep", "Queue",
    "threading", "Thread", "Lock", "Event", "subprocess", "run", "Popen", "check_output",
    "logging", "getLogger", "debug", "info", "warning", "error", "critical", "basicConfig",
    "unittest", "pytest", "fixture", "parametrize", "sqlite3", "connect", "execute",
    "fetchone", "fetchall", "commit", "close", "csv", "reader", "writer", "DictReader",
    "DictWriter", "argparse", "ArgumentParser", "add_argument", "parse_args", "main", "args",
    "kwargs", "setup", "teardown", "yield", "raise_for_status", "requests", "get", "post",
    "put", "delete", "session", "responses",
];

const PHP: &[&str] = &[
    "abstract", "and", "array", "as", "break", "callable", "case", "catch", "class", "clone",
    "const", "continue", "declare", "default", "do", "echo", "else", "elseif", "empty",
    "enddeclare", "endfor", "endforeach", "endif", "endswitch", "endwhile", "enum", "eval",
    "exit", "extends", "final", "finally", "fn", "for", "foreach", "function", "global", "goto",
    "if", "implements", "include", "include_once", "instanceof", "insteadof", "interface",
    "isset", "list", "match", "namespace", "new", "or", "print", "private", "protected",
    "public", "readonly", "require", "require_once", "return", "static", "switch", "throw",
    "trait", "try", "unset", "use", "var", "while", "xor", "yield", "from", "true", "false",
    "null", "self", "parent", "this", "string", "int", "float", "bool", "array", "object",
    "mixed", "void", "never", "iterable", "String", "strlen", "strpos", "stripos", "str_replace",
    "str_contains", "str_starts_with", "str_ends_with", "substr", "strtolower", "strtoupper",
    "ucfirst", "ucwords", "trim", "ltrim", "rtrim", "explode", "implode", "sprintf",
    "printf", "number_format", "count", "array_key_exists", "array_keys", "array_values",
    "array_map", "array_filter", "array_reduce", "array_merge", "array_merge_recursive",
    "array_slice", "array_splice", "array_search", "array_unique", "array_push", "array_pop",
    "array_shift", "array_unshift", "in_array", "sort", "rsort", "usort", "ksort", "asort",
    "json_encode", "json_decode", "serialize", "unserialize", "file_get_contents",
    "file_put_contents", "fopen", "fclose", "fread", "fwrite", "fgets", "file_exists", "is_file",
    "is_dir", "mkdir", "rmdir", "unlink", "scandir", "glob", "basename", "dirname", "realpath",
    "preg_match", "preg_match_all", "preg_replace", "preg_split", "htmlspecialchars",
    "html_entity_decode", "urlencode", "urldecode", "header", "setcookie", "session_start",
    "print_r", "var_dump", "var_export", "error_log", "date", "time", "strtotime", "mktime",
    "date_default_timezone_set", "function_exists", "class_exists", "method_exists",
    "property_exists", "call_user_func", "PDO", "Exception", "Error", "RuntimeException",
    "InvalidArgumentException", "stdClass", "Closure", "Generator", "Traversable", "Iterator",
    "ArrayAccess", "Countable", "Stringable", "self", "parent", "static", "namespace",
    "use", "autoload", "composer", "namespace", "interface", "trait",
];

const JAVA: &[&str] = &[
    "abstract", "assert", "boolean", "break", "byte", "case", "catch", "char", "class", "const",
    "continue", "default", "do", "double", "else", "enum", "extends", "final", "finally", "float",
    "for", "goto", "if", "implements", "import", "instanceof", "int", "interface", "long",
    "native", "new", "package", "private", "protected", "public", "record", "return", "sealed",
    "short", "static", "strictfp", "super", "switch", "synchronized", "this", "throw", "throws",
    "transient", "try", "var", "void", "volatile", "while", "true", "false", "null", "yield",
    "String", "Object", "System", "Math", "Integer", "Long", "Double", "Float", "Boolean",
    "Character", "Byte", "Short", "Number", "BigDecimal", "BigInteger", "List", "ArrayList",
    "LinkedList", "Map", "HashMap", "LinkedHashMap", "TreeMap", "Set", "HashSet", "TreeSet",
    "Queue", "Deque", "ArrayDeque", "PriorityQueue", "Optional", "Stream", "Collectors",
    "StringBuilder", "StringBuffer", "StringJoiner", "Arrays", "Collections", "Comparator",
    "Iterable", "Iterator", "Collection", "Exception", "RuntimeException",
    "IllegalArgumentException", "IllegalStateException", "NullPointerException", "IOException",
    "FileNotFoundException", "ClassNotFoundException", "Override", "Deprecated",
    "SuppressWarnings", "FunctionalInterface", "AutoCloseable", "Comparable", "Serializable",
    "Thread", "Runnable", "ExecutorService", "Executors", "CompletableFuture", "Duration",
    "Instant", "LocalDate", "LocalTime", "LocalDateTime", "DateTimeFormatter", "ZoneId",
    "Files", "Path", "Paths", "File", "Reader", "Writer", "BufferedReader", "BufferedWriter",
    "InputStream", "OutputStream", "Scanner", "println", "print", "printf", "format", "equals",
    "hashCode", "toString", "length", "size", "isEmpty", "get", "put", "add", "remove",
    "contains", "containsKey", "keySet", "values", "entrySet", "stream", "filter", "map",
    "collect", "forEach", "reduce", "sorted", "distinct", "limit", "skip", "toList", "of",
    "ofNullable", "orElse", "orElseThrow", "ifPresent", "isPresent", "parseInt", "parseDouble",
    "valueOf", "main", "args", "void", "extends", "implements", "instanceof", "this", "super",
];

const RUST: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum",
    "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move",
    "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true",
    "type", "unsafe", "use", "where", "while", "yield", "Box", "Option", "Result", "String",
    "str", "Vec", "HashMap", "HashSet", "BTreeMap", "BTreeSet", "VecDeque", "BinaryHeap", "Rc",
    "Arc", "Cell", "RefCell", "Mutex", "RwLock", "Cow", "Iterator", "IntoIterator", "From",
    "Into", "TryFrom", "TryInto", "Default", "Clone", "Copy", "Debug", "Display", "Error",
    "Send", "Sync", "Sized", "Fn", "FnMut", "FnOnce", "Some", "None", "Ok", "Err", "println",
    "print", "eprintln", "eprint", "format", "write", "writeln", "vec", "panic", "assert",
    "assert_eq", "assert_ne", "debug_assert", "matches", "todo", "unimplemented", "unreachable",
    "dbg", "include_str", "include_bytes", "concat", "stringify", "println", "unwrap",
    "expect", "iter", "into_iter", "iter_mut", "collect", "filter", "filter_map", "map",
    "flat_map", "fold", "for_each", "any", "all", "find", "position", "count", "sum", "product",
    "zip", "enumerate", "chain", "take", "skip", "rev", "peekable", "next", "push", "pop",
    "insert", "remove", "retain", "clear", "extend", "drain", "get", "get_mut", "len",
    "is_empty", "first", "last", "contains", "contains_key", "keys", "values", "entry", "or_insert",
    "to_string", "to_owned", "as_str", "as_ref", "as_mut", "as_slice", "clone", "into", "from",
    "parse", "split", "split_whitespace", "splitn", "lines", "trim", "trim_start", "trim_end",
    "starts_with", "ends_with", "replace", "chars", "bytes", "char_indices", "as_bytes",
    "to_lowercase", "to_uppercase", "parse", "spawn", "join", "sleep", "read", "write", "open",
    "create", "create_dir_all", "read_to_string", "write_all", "Path", "PathBuf", "File", "Read",
    "Write", "BufRead", "BufReader", "BufWriter", "io", "fs", "env", "args", "current_dir",
    "std", "core", "alloc", "cfg", "derive", "serde", "egui", "eframe", "egui_glow", "tokio",
    "chrono", "anyhow", "thiserror", "log", "tracing", "regex", "rand", "clap", "Kodemo",
];

const C: &[&str] = &[
    "auto", "break", "case", "char", "const", "continue", "default", "do", "double", "else",
    "enum", "extern", "float", "for", "goto", "if", "inline", "int", "long", "register",
    "restrict", "return", "short", "signed", "sizeof", "static", "struct", "switch", "typedef",
    "union", "unsigned", "void", "volatile", "while", "_Bool", "_Complex", "_Generic",
    "_Static_assert", "NULL", "size_t", "ssize_t", "ptrdiff_t", "intptr_t", "uintptr_t", "int8_t",
    "int16_t", "int32_t", "int64_t", "uint8_t", "uint16_t", "uint32_t", "uint64_t", "bool",
    "true", "false", "printf", "fprintf", "sprintf", "snprintf", "vprintf", "scanf", "fscanf",
    "sscanf", "puts", "putchar", "getchar", "gets", "fgets", "fputs", "perror", "malloc",
    "calloc", "realloc", "free", "memcpy", "memmove", "memset", "memcmp", "strlen", "strcmp",
    "strncmp", "strcpy", "strncpy", "strcat", "strncat", "strchr", "strrchr", "strstr",
    "strtok", "strdup", "atoi", "atol", "atof", "strtol", "strtoul", "strtod", "fopen",
    "fclose", "fread", "fwrite", "fseek", "ftell", "rewind", "fflush", "feof", "ferror", "stdin",
    "stdout", "stderr", "FILE", "exit", "abort", "atexit", "system", "getenv", "setenv", "main",
    "argc", "argv", "assert", "errno", "time", "clock", "difftime", "mktime", "localtime",
    "gmtime", "strftime", "sqrt", "pow", "abs", "fabs", "ceil", "floor", "round", "sin", "cos",
    "tan", "log", "log10", "exp", "rand", "srand", "RAND_MAX", "qsort", "bsearch", "isalpha",
    "isdigit", "isspace", "isupper", "islower", "toupper", "tolower", "isalnum", "isprint",
    "uint32", "int32", "uint64", "int64",
];

const CPP: &[&str] = &[
    "alignas", "alignof", "and", "and_eq", "asm", "bitand", "bitor", "catch", "class", "compl",
    "concept", "constexpr", "consteval", "constinit", "const_cast", "co_await", "co_return",
    "co_yield", "decltype", "delete", "dynamic_cast", "explicit", "export", "friend", "mutable",
    "namespace", "new", "noexcept", "not", "not_eq", "operator", "or", "or_eq", "private",
    "protected", "public", "reinterpret_cast", "requires", "static_assert", "static_cast",
    "template", "this", "thread_local", "throw", "try", "typeid", "typename", "using", "virtual",
    "xor", "xor_eq", "override", "final", "nullptr", "auto", "std", "string", "wstring",
    "string_view", "vector", "array", "deque", "list", "forward_list", "map", "unordered_map",
    "multimap", "set", "unordered_set", "multiset", "stack", "queue", "priority_queue", "pair",
    "tuple", "optional", "variant", "any", "function", "reference_wrapper", "unique_ptr",
    "shared_ptr", "weak_ptr", "make_unique", "make_shared", "cout", "cin", "cerr", "clog",
    "endl", "getline", "iostream", "fstream", "sstream", "iomanip", "algorithm", "numeric",
    "utility", "memory", "thread", "mutex", "atomic", "chrono", "filesystem", "regex", "random",
    "sort", "stable_sort", "find", "find_if", "for_each", "transform", "copy", "copy_if",
    "count", "count_if", "accumulate", "reduce", "inner_product", "min", "max", "min_element",
    "max_element", "swap", "move", "forward", "begin", "end", "size", "empty", "push_back",
    "emplace_back", "pop_back", "insert", "erase", "clear", "reserve", "resize", "at", "front",
    "back", "data", "c_str", "substr", "length", "compare", "append", "to_string", "stoi",
    "stol", "stod", "stof", "printf", "main", "int", "float", "double", "char", "bool", "void",
    "const", "static", "inline", "unsigned", "long", "short", "struct", "union", "enum",
];

const GO: &[&str] = &[
    "break", "case", "chan", "const", "continue", "default", "defer", "else", "fallthrough",
    "for", "func", "go", "goto", "if", "import", "interface", "map", "package", "range",
    "return", "select", "struct", "switch", "type", "var", "bool", "byte", "complex64",
    "complex128", "error", "float32", "float64", "int", "int8", "int16", "int32", "int64",
    "rune", "string", "uint", "uint8", "uint16", "uint32", "uint64", "uintptr", "true", "false",
    "nil", "iota", "append", "cap", "close", "complex", "copy", "delete", "imag", "len", "make",
    "new", "panic", "print", "println", "real", "recover", "clear", "min", "max", "fmt",
    "Println", "Printf", "Sprintf", "Errorf", "Sprint", "Scanln", "Scanf", "context", "Context",
    "Background", "WithCancel", "WithTimeout", "WithValue", "sync", "WaitGroup", "Mutex",
    "RWMutex", "Once", "Map", "errors", "New", "Is", "As", "Unwrap", "strings", "Contains",
    "HasPrefix", "HasSuffix", "Split", "Join", "TrimSpace", "ReplaceAll", "ToLower", "ToUpper",
    "strconv", "Atoi", "Itoa", "ParseInt", "ParseFloat", "FormatInt", "time", "Now", "Since",
    "Sleep", "Duration", "Time", "http", "Get", "Post", "HandleFunc", "ListenAndServe",
    "Request", "ResponseWriter", "Client", "Server", "json", "Marshal", "Unmarshal",
    "NewEncoder", "NewDecoder", "os", "Args", "Exit", "Getenv", "Setenv", "ReadFile", "WriteFile",
    "Open", "Create", "Remove", "MkdirAll", "Stat", "File", "io", "Reader", "Writer", "ReadAll",
    "Copy", "EOF", "log", "Print", "Fatal", "Fatalf", "Printf", "sort", "Slice", "Ints",
    "Strings", "math", "Sqrt", "Pow", "Abs", "Max", "Min", "rand", "Intn", "Seed", "main",
];

const SQL: &[&str] = &[
    "add", "all", "alter", "and", "any", "as", "asc", "backup", "between", "by", "case", "check",
    "column", "constraint", "create", "database", "default", "delete", "desc", "distinct", "drop",
    "exec", "exists", "foreign", "from", "full", "group", "having", "in", "index", "inner",
    "insert", "into", "is", "join", "key", "left", "like", "ilike", "limit", "not", "null", "on",
    "or", "order", "outer", "primary", "procedure", "right", "rownum", "select", "set", "table",
    "top", "truncate", "union", "unique", "update", "values", "view", "where", "with", "returning",
    "offset", "fetch", "next", "distinct", "count", "sum", "avg", "min", "max", "coalesce",
    "nullif", "cast", "convert", "round", "floor", "ceil", "abs", "length", "lower", "upper",
    "trim", "concat", "substring", "replace", "now", "current_date", "current_timestamp",
    "date_trunc", "extract", "to_char", "to_date", "generate_series", "row_number", "rank",
    "dense_rank", "over", "partition", "window", "varchar", "text", "char", "integer", "int",
    "bigint", "smallint", "numeric", "decimal", "real", "double", "boolean", "timestamp",
    "timestamptz", "date", "time", "interval", "uuid", "json", "jsonb", "serial", "bigserial",
    "bytea", "begin", "commit", "rollback", "savepoint", "transaction", "grant", "revoke",
    "trigger", "function", "returns", "language", "declare", "loop", "while", "if", "then",
    "else", "end", "cascade", "restrict", "references", "auto_increment", "identity", "schema",
    "explain", "analyze", "vacuum", "pragma", "sqlite_master",
];

const SHELL: &[&str] = &[
    "alias", "bg", "bind", "break", "builtin", "case", "cd", "command", "continue", "declare",
    "do", "done", "echo", "elif", "else", "esac", "eval", "exec", "exit", "export", "false",
    "fg", "fi", "for", "function", "getopts", "hash", "if", "in", "jobs", "kill", "let", "local",
    "printf", "pwd", "read", "readonly", "return", "select", "set", "shift", "source", "test",
    "then", "time", "times", "trap", "true", "type", "typeset", "ulimit", "umask", "unalias",
    "unset", "until", "wait", "while", "sudo", "git", "cargo", "rustc", "grep", "egrep", "sed",
    "awk", "find", "xargs", "curl", "wget", "chmod", "chown", "chgrp", "mkdir", "rmdir", "rm",
    "cp", "mv", "ls", "cat", "less", "more", "tail", "head", "touch", "make", "npm", "npx",
    "yarn", "pnpm", "node", "deno", "bun", "python", "python3", "pip", "pip3", "venv", "poetry",
    "docker", "podman", "docker-compose", "kubectl", "systemctl", "service", "journalctl", "ssh",
    "scp", "rsync", "tar", "zip", "unzip", "gzip", "gunzip", "env", "printenv", "which",
    "whereis", "whoami", "id", "groups", "uname", "hostname", "date", "cal", "df", "du", "free",
    "top", "htop", "ps", "killall", "pkill", "pgrep", "nohup", "screen", "tmux", "cron",
    "crontab", "apt", "apt-get", "dpkg", "snap", "flatpak", "pacman", "dnf", "yum", "brew",
    "sort", "uniq", "wc", "tr", "cut", "paste", "join", "split", "tee", "diff", "cmp", "comm",
    "stat", "file", "ln", "readlink", "realpath", "basename", "dirname", "md5sum", "sha256sum",
    "ping", "netstat", "ss", "ip", "ifconfig", "dig", "nslookup", "nc", "openssl", "gpg",
    "jq", "yq", "tree", "watch", "timeout", "yes", "seq", "expr", "bc", "man", "info", "help",
    "bash", "sh", "zsh", "fish", "source", "export", "PATH", "HOME", "PWD", "USER", "SHELL",
];

const JSON: &[&str] = &[
    "true", "false", "null", "object", "array", "string", "number", "boolean", "value", "values",
    "version", "name", "description", "dependencies", "devDependencies", "peerDependencies",
    "optionalDependencies", "scripts", "main", "module", "types", "exports", "files", "bin",
    "license", "author", "contributors", "repository", "bugs", "homepage", "keywords", "private",
    "package", "packageManager", "engines", "browserslist", "build", "target", "features",
    "workspace", "workspaces", "edition", "profile", "release", "debug", "test", "lint",
    "format", "start", "dev", "serve", "config", "settings", "schema", "type", "id", "title",
    "content", "items", "properties", "required", "default", "enum", "minimum", "maximum",
    "pattern", "format", "additionalProperties", "definitions", "$schema", "$ref", "$id",
    "allOf", "anyOf", "oneOf", "not", "if", "then", "else", "data", "error", "message", "code",
    "status", "success", "results", "meta", "pagination", "total", "offset", "limit", "count",
];

const MARKDOWN: &[&str] = &[
    "title", "description", "features", "installation", "installing", "usage", "quickstart",
    "configuration", "config", "license", "contributing", "screenshot",
    "screenshots", "example", "examples", "documentation", "docs", "requirements", "changelog",
    "roadmap", "support", "credits", "acknowledgements",    "contents", "intro",
    "introduction", "overview", "api", "reference", "guide", "tutorial", "faq", "todo",
    "notes", "summary", "resources", "links", "acknowledgments", "authors", "sponsors",
    "security", "testing", "deployment", "architecture", "structure", "benchmarks",
];

const TOML: &[&str] = &[
    "true", "false", "version", "name", "description", "authors", "license", "edition",
    "rust-version", "readme", "repository", "homepage", "documentation", "keywords", "categories",
    "dependencies", "dev-dependencies", "build-dependencies", "features", "workspace", "members",
    "exclude", "include", "package", "profile", "release", "debug", "default", "opt-level", "lto",
    "codegen-units", "strip", "panic", "inherits", "target", "bin", "lib", "test", "bench",
    "example", "path", "git", "branch", "tag", "rev", "optional", "workspace", "tool", "env",
];

const YAML: &[&str] = &[
    "true", "false", "null", "yes", "no", "on", "off", "name", "version", "description", "author",
    "license", "services", "image", "container_name", "ports", "volumes", "environment", "env",
    "depends_on", "restart", "build", "context", "dockerfile", "command", "entrypoint", "healthcheck",
    "networks", "steps", "jobs", "runs-on", "uses", "with", "run", "secrets", "needs", "strategy",
    "matrix", "branch", "branches", "tags", "on", "workflow_dispatch", "schedule", "permissions",
    "concurrency", "timeout-minutes", "continue-on-error", "if", "id", "outputs", "artifacts",
    "checkout", "setup", "install", "cache", "deploy", "stages", "stage", "script", "before_script",
    "after_script", "only", "except", "variables", "extends", "include", "apiVersion", "kind",
    "metadata", "spec", "labels", "annotations", "selector", "template", "containers", "replicas",
    "resources", "limits", "requests", "host", "hosts", "tasks", "handlers", "become", "vars",
];

const CSHARP: &[&str] = &[
    "abstract", "add", "alias", "and", "as", "ascending", "async", "await", "base", "bool",
    "break", "by", "byte", "case", "catch", "char", "checked", "class", "const", "continue",
    "decimal", "default", "delegate", "descending", "do", "double", "dynamic", "else", "enum",
    "equals", "event", "explicit", "extern", "false", "finally", "fixed", "float", "for",
    "foreach", "from", "get", "global", "goto", "group", "if", "implicit", "in", "init",
    "int", "interface", "internal", "into", "is", "join", "let", "lock", "long", "nameof",
    "namespace", "new", "not", "notnull", "null", "object", "on", "operator", "or", "orderby",
    "out", "override", "params", "partial", "private", "protected", "public", "readonly",
    "record", "ref", "remove", "required", "return", "sbyte", "sealed", "select", "set",
    "short", "sizeof", "stackalloc", "static", "string", "struct", "switch", "this", "throw",
    "true", "try", "typeof", "uint", "ulong", "unchecked", "unsafe", "ushort", "using", "value",
    "var", "virtual", "void", "volatile", "when", "where", "while", "with", "yield",
    "Console", "WriteLine", "ReadLine", "StringBuilder", "List", "Dictionary", "HashSet", "Queue",
    "Stack", "LinkedList", "IEnumerable", "IList", "IDictionary", "Task", "TaskCompletionSource",
    "CancellationToken", "Exception", "ArgumentException", "InvalidOperationException", "LINQ",
    "Select", "Where", "OrderBy", "FirstOrDefault", "Any", "All", "Count", "ToList", "ToArray",
    "Add", "Remove", "Contains", "TryGetValue", "TryParse", "Parse", "ToString", "Equals",
    "GetHashCode", "Dispose", "IDisposable", "Span", "Memory", "DateTime", "TimeSpan", "Guid",
    "Math", "Random", "Regex", "File", "Directory", "Path", "Stream", "StreamReader", "StreamWriter",
];

const KOTLIN: &[&str] = &[
    "abstract", "actual", "annotation", "as", "break", "by", "catch", "class", "companion",
    "const", "constructor", "continue", "crossinline", "data", "delegate", "do", "dynamic", "else",
    "enum", "expect", "external", "false", "field", "file", "final", "finally", "for", "fun",
    "get", "if", "import", "in", "infix", "init", "inline", "inner", "interface", "internal", "is",
    "lateinit", "noinline", "null", "object", "open", "operator", "out", "override", "package",
    "param", "private", "property", "protected", "public", "receiver", "reified", "return", "sealed",
    "set", "setparam", "super", "suspend", "tailrec", "this", "throw", "true", "try", "typealias",
    "typeof", "val", "value", "var", "vararg", "when", "where", "while", "it", "also", "apply",
    "let", "run", "with", "takeIf", "takeUnless", "runCatching", "require", "check", "lazy",
    "String", "Int", "Long", "Double", "Float", "Boolean", "Char", "Byte", "Short", "Any",
    "Unit", "Nothing", "Array", "List", "MutableList", "Map", "MutableMap", "Set", "MutableSet",
    "Sequence", "Pair", "Triple", "Result", "Throwable", "Exception", "RuntimeException",
    "println", "print", "readLine", "listOf", "mutableListOf", "mapOf", "mutableMapOf", "setOf",
    "emptyList", "emptyMap", "arrayOf", "intArrayOf", "repeat", "forEach", "map", "filter",
    "fold", "reduce", "sortedBy", "groupBy", "associateBy", "joinToString", "first", "last", "sum",
    "CoroutineScope", "launch", "async", "await", "Job", "Dispatchers", "Flow", "StateFlow",
];

const LUA: &[&str] = &[
    "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "goto", "if",
    "in", "local", "nil", "not", "or", "repeat", "return", "then", "true", "until", "while",
    "self", "ipairs", "pairs", "next", "select", "type", "tostring", "tonumber", "print", "assert",
    "error", "pcall", "xpcall", "setmetatable", "getmetatable", "rawget", "rawset", "rawequal",
    "rawlen", "require", "collectgarbage", "dofile", "load", "loadfile", "table", "insert",
    "remove", "concat", "sort", "unpack", "pack", "string", "format", "sub", "len", "lower",
    "upper", "rep", "find", "match", "gmatch", "gsub", "byte", "char", "math", "abs", "ceil",
    "floor", "max", "min", "sqrt", "pow", "random", "randomseed", "huge", "pi", "io", "open",
    "read", "write", "close", "lines", "os", "time", "clock", "date", "getenv", "exit", "coroutine",
    "create", "resume", "yield", "status", "wrap", "running", "utf8", "charpattern", "codepoint",
    "garray", "len", "offset", "codepoint",
];

const SWIFT: &[&str] = &[
    "associatedtype", "as", "async", "await", "break", "case", "catch", "class", "continue",
    "default", "defer", "deinit", "do", "else", "enum", "extension", "fallthrough", "false",
    "fileprivate", "final", "for", "func", "get", "guard", "if", "import", "in", "indirect",
    "init", "inout", "internal", "is", "lazy", "let", "mutating", "nil", "nonmutating", "open",
    "operator", "optional", "override", "private", "protocol", "public", "repeat", "required",
    "rethrows", "return", "self", "Self", "set", "some", "static", "struct", "subscript", "super",
    "switch", "throw", "throws", "true", "try", "typealias", "var", "weak", "where", "while",
    "String", "Int", "Double", "Float", "Bool", "Character", "Array", "Dictionary", "Set",
    "Optional", "Result", "Error", "Codable", "Encodable", "Decodable", "Equatable", "Hashable",
    "Identifiable", "Comparable", "CustomStringConvertible", "AnyObject", "Any", "Void", "Never",
    "print", "debugPrint", "dump", "fatalError", "precondition", "assert", "map", "compactMap",
    "flatMap", "filter", "reduce", "forEach", "sorted", "contains", "first", "last", "append",
    "remove", "insert", "count", "isEmpty", "URL", "URLSession", "Data", "Date", "JSONDecoder",
    "JSONEncoder", "DispatchQueue", "Task", "MainActor", "Publisher", "ObservableObject", "Published",
];

const RUBY: &[&str] = &[
    "BEGIN", "END", "alias", "and", "begin", "break", "case", "class", "def", "defined", "do",
    "else", "elsif", "end", "ensure", "false", "for", "if", "in", "module", "next", "nil",
    "not", "or", "redo", "rescue", "retry", "return", "self", "super", "then", "true", "undef",
    "unless", "until", "when", "while", "yield", "require", "require_relative", "include", "extend",
    "prepend", "attr_accessor", "attr_reader", "attr_writer", "private", "protected", "public",
    "module_function", "raise", "rescue", "puts", "print", "p", "pp", "gets", "loop", "lambda",
    "proc", "block_given", "catch", "throw", "sleep", "exit", "abort", "at_exit", "freeze",
    "frozen", "dup", "clone", "tap", "then", "yield_self", "each", "map", "select", "reject",
    "reduce", "inject", "find", "detect", "sort_by", "group_by", "partition", "zip", "flatten",
    "compact", "uniq", "tally", "sum", "min", "max", "String", "Integer", "Float", "Array",
    "Hash", "Symbol", "Range", "Proc", "Struct", "OpenStruct", "Time", "File", "Dir", "IO",
    "JSON", "YAML", "Regexp", "Exception", "StandardError", "ArgumentError", "RuntimeError",
];

const DART: &[&str] = &[
    "abstract", "as", "assert", "async", "await", "base", "break", "case", "catch", "class",
    "const", "continue", "covariant", "default", "deferred", "do", "dynamic", "else", "enum",
    "export", "extends", "extension", "external", "factory", "false", "final", "finally", "for",
    "Function", "get", "hide", "if", "implements", "import", "in", "interface", "is", "late",
    "library", "mixin", "new", "null", "on", "operator", "part", "required", "rethrow", "return",
    "sealed", "set", "show", "static", "super", "switch", "sync", "this", "throw", "true", "try",
    "typedef", "var", "void", "when", "while", "with", "yield", "String", "int", "double", "num",
    "bool", "List", "Map", "Set", "Iterable", "Future", "Stream", "Object", "dynamic", "print",
    "debugPrint", "map", "where", "forEach", "reduce", "fold", "firstWhere", "any", "every",
    "contains", "length", "isEmpty", "add", "remove", "putIfAbsent", "jsonDecode", "jsonEncode",
    "Widget", "BuildContext", "StatelessWidget", "StatefulWidget", "State", "setState", "runApp",
];

const SCALA: &[&str] = &[
    "abstract", "case", "catch", "class", "def", "do", "else", "enum", "export", "extends",
    "false", "final", "finally", "for", "forSome", "given", "if", "implicit", "import", "lazy",
    "match", "new", "null", "object", "override", "package", "private", "protected", "return",
    "sealed", "super", "then", "this", "throw", "trait", "true", "try", "type", "using", "val",
    "var", "while", "with", "yield", "String", "Int", "Long", "Double", "Float", "Boolean",
    "Char", "Unit", "Any", "AnyRef", "Nothing", "Option", "Some", "None", "Either", "Left",
    "Right", "Try", "Success", "Failure", "Future", "List", "Seq", "Vector", "Map", "Set",
    "Array", "println", "print", "require", "assert", "map", "flatMap", "filter", "foldLeft",
    "foldRight", "foreach", "collect", "groupBy", "sortBy", "mkString", "head", "tail", "isEmpty",
];

const R_LANG: &[&str] = &[
    "break", "else", "FALSE", "for", "function", "if", "Inf", "NA", "NaN", "next", "NULL",
    "repeat", "return", "TRUE", "while", "in", "library", "require", "source", "print", "cat",
    "paste", "paste0", "sprintf", "message", "warning", "stop", "tryCatch", "c", "list", "data.frame",
    "matrix", "array", "factor", "vector", "seq", "seq_len", "rep", "length", "names", "head",
    "tail", "str", "summary", "class", "typeof", "is.na", "as.numeric", "as.character", "apply",
    "lapply", "sapply", "vapply", "mapply", "tapply", "Map", "Reduce", "Filter", "subset", "merge",
    "aggregate", "order", "sort", "unique", "which", "match", "%in%", "mean", "median", "sd", "var",
    "min", "max", "sum", "prod", "range", "quantile", "cor", "lm", "glm", "plot", "ggplot",
    "read.csv", "write.csv", "read.table", "library", "install.packages", "setwd", "getwd",
];

const PERL: &[&str] = &[
    "break", "continue", "do", "else", "elsif", "for", "foreach", "given", "goto", "if",
    "last", "local", "my", "next", "no", "our", "package", "redo", "require", "return",
    "state", "sub", "unless", "until", "use", "when", "while", "print", "printf", "say",
    "warn", "die", "croak", "eval", "scalar", "keys", "values", "each", "push", "pop", "shift",
    "unshift", "splice", "join", "split", "map", "grep", "sort", "reverse", "chomp", "chop",
    "lc", "uc", "lcfirst", "ucfirst", "length", "substr", "index", "rindex", "sprintf", "open",
    "close", "read", "write", "chdir", "mkdir", "unlink", "rename", "stat", "exists", "defined",
    "undef", "ref", "bless", "new", "shift", "wantarray", "STDIN", "STDOUT", "STDERR", "ENV",
];

const ELIXIR: &[&str] = &[
    "after", "alias", "and", "case", "catch", "cond", "def", "defmodule", "defp", "defstruct",
    "defprotocol", "defimpl", "defdelegate", "defguard", "defmacro", "defmacrop", "do", "else",
    "end", "false", "fn", "for", "if", "import", "in", "nil", "not", "or", "quote", "raise",
    "receive", "require", "rescue", "super", "then", "true", "try", "unless", "unquote", "use",
    "when", "with", "Enum", "map", "filter", "reduce", "each", "find", "sort", "group_by",
    "Map", "get", "put", "update", "keys", "values", "merge", "List", "first", "last", "flatten",
    "String", "split", "trim", "upcase", "downcase", "replace", "contains", "length", "IO", "puts",
    "inspect", "gets", "File", "read", "write", "stream", "Path", "join", "Agent", "GenServer",
    "Task", "async", "await", "Supervisor", "start_link", "Application", "Logger", "info", "error",
];

const HASKELL: &[&str] = &[
    "as", "case", "class", "data", "default", "deriving", "do", "else", "foreign", "hiding",
    "if", "import", "in", "infix", "infixl", "infixr", "instance", "let", "module", "newtype",
    "of", "qualified", "then", "type", "where", "Int", "Integer", "Float", "Double", "Char",
    "String", "Bool", "Maybe", "Just", "Nothing", "Either", "Left", "Right", "Ordering", "LT",
    "EQ", "GT", "IO", "pure", "return", "fmap", "mapM", "mapM_", "forM", "forM_", "sequence",
    "sequence_", "traverse", "foldr", "foldl", "foldMap", "concat", "concatMap", "filter", "head",
    "tail", "init", "last", "length", "null", "reverse", "take", "drop", "elem", "notElem", "zip",
    "zipWith", "show", "read", "putStr", "putStrLn", "print", "getLine", "readFile", "writeFile",
];

const ZIG: &[&str] = &[
    "align", "allowzero", "and", "anyframe", "anytype", "asm", "async", "await", "break", "callconv",
    "catch", "comptime", "const", "continue", "defer", "else", "enum", "errdefer", "error", "export",
    "extern", "false", "fn", "for", "if", "inline", "noalias", "noinline", "nosuspend", "null",
    "opaque", "or", "orelse", "packed", "pub", "resume", "return", "struct", "suspend", "switch",
    "test", "threadlocal", "true", "try", "union", "unreachable", "usingnamespace", "var", "volatile",
    "while", "std", "debug", "print", "allocator", "ArrayList", "StringHashMap", "AutoHashMap",
    "HashMap", "Array", "Slice", "Optional", "Error", "anyerror", "@import", "@intCast", "@as",
    "@sizeOf", "@alignOf", "@typeInfo", "@ptrCast", "@memcpy", "@memset",
];

const NIM: &[&str] = &[
    "and", "as", "asm", "bind", "block", "break", "case", "cast", "concept", "const", "continue",
    "converter", "defer", "discard", "distinct", "div", "do", "elif", "else", "end", "enum",
    "except", "export", "finally", "for", "from", "func", "if", "import", "in", "include", "is",
    "isnot", "iterator", "let", "macro", "method", "mixin", "mod", "nil", "not", "notin", "object",
    "of", "or", "out", "proc", "ptr", "raise", "ref", "return", "shl", "shr", "static", "template",
    "try", "tuple", "type", "using", "var", "when", "while", "with", "xor", "yield", "echo", "len",
    "add", "del", "pop", "newSeq", "high", "low", "ord", "chr", "int", "float", "string", "seq",
    "array", "Table", "HashSet", "Option", "some", "none", "isSome", "isNone", "get", "result",
];

const JULIA: &[&str] = &[
    "abstract", "baremodule", "begin", "break", "catch", "const", "continue", "do", "else",
    "elseif", "end", "export", "false", "finally", "for", "function", "global", "if", "import",
    "in", "let", "local", "macro", "module", "quote", "return", "struct", "true", "try", "using",
    "while", "where", "mutable", "primitive", "type", "print", "println", "show", "display",
    "push", "pop", "append", "length", "size", "axes", "eachindex", "enumerate", "zip", "map",
    "filter", "reduce", "foldl", "foldr", "sort", "sortperm", "unique", "findall", "findfirst",
    "sum", "prod", "maximum", "minimum", "extrema", "mean", "median", "std", "var", "range",
    "collect", "Array", "Vector", "Matrix", "Dict", "Set", "Tuple", "NamedTuple", "String",
    "Int", "Float64", "Bool", "Nothing", "Missing", "Union", "DataType", "abstract type",
];

const POWERSHELL: &[&str] = &[
    "begin", "break", "catch", "class", "continue", "data", "do", "dynamicparam", "else",
    "elseif", "end", "enum", "exit", "filter", "finally", "for", "foreach", "from", "function",
    "if", "in", "param", "process", "return", "switch", "throw", "trap", "try", "until", "using",
    "while", "workflow", "Write-Output", "Write-Host", "Write-Error", "Write-Warning", "Write-Verbose",
    "Get-Item", "Get-ChildItem", "Set-Item", "Remove-Item", "Copy-Item", "Move-Item", "New-Item",
    "Test-Path", "Get-Content", "Set-Content", "Add-Content", "Select-Object", "Where-Object",
    "ForEach-Object", "Sort-Object", "Group-Object", "Measure-Object", "ConvertTo-Json",
    "ConvertFrom-Json", "Invoke-WebRequest", "Invoke-RestMethod", "Start-Process", "Get-Process",
    "Stop-Process", "Get-Service", "Start-Service", "Stop-Service", "Get-Command", "Get-Help",
    "Get-Location", "Set-Location", "Get-Date", "Join-Path", "Split-Path", "Resolve-Path",
];

const ASSEMBLY: &[&str] = &[
    "section", "global", "extern", "bits", "default", "align", "db", "dw", "dd", "dq", "equ",
    "times", "byte", "word", "dword", "qword", "resb", "resw", "resd", "resq", "org", "mov",
    "lea", "push", "pop", "add", "sub", "mul", "imul", "div", "idiv", "inc", "dec", "and",
    "or", "xor", "not", "neg", "shl", "shr", "sal", "sar", "rol", "ror", "cmp", "test",
    "jmp", "je", "jne", "jz", "jnz", "jg", "jge", "jl", "jle", "ja", "jb", "call", "ret",
    "leave", "nop", "int", "syscall", "loop", "rep", "movs", "stos", "lods", "scas", "cmps",
    "eax", "ebx", "ecx", "edx", "esi", "edi", "esp", "ebp", "rax", "rbx", "rcx", "rdx",
    "rsi", "rdi", "rsp", "rbp", "r8", "r9", "r10", "r11", "r12", "r13", "r14", "r15",
];

const SOLIDITY: &[&str] = &[
    "abstract", "address", "anonymous", "as", "assembly", "break", "calldata", "catch", "constant",
    "constructor", "continue", "contract", "delete", "do", "else", "emit", "enum", "error", "event",
    "external", "fallback", "false", "for", "function", "if", "immutable", "import", "indexed",
    "interface", "internal", "is", "library", "mapping", "memory", "modifier", "new", "override",
    "payable", "pragma", "private", "public", "pure", "receive", "return", "returns", "revert",
    "storage", "struct", "true", "try", "type", "unchecked", "using", "view", "virtual", "while",
    "uint", "uint256", "int", "int256", "bytes", "bytes32", "string", "bool", "mapping", "msg",
    "sender", "value", "data", "block", "timestamp", "number", "tx", "origin", "require", "assert",
    "keccak256", "abi", "encode", "encodePacked", "decode", "payable", "selfdestruct", "transfer",
    "call", "delegatecall", "staticcall", "balance", "this", "super", "IERC20", "IERC721", "ERC20",
];

const OBJECTIVE_C: &[&str] = &[
    "@autoreleasepool", "@catch", "@class", "@dynamic", "@encode", "@end", "@finally",
    "@implementation", "@interface", "@optional", "@property", "@protocol", "@required",
    "@selector", "@synchronized", "@synthesize", "@throw", "@try", "auto", "break", "case",
    "char", "const", "continue", "default", "do", "double", "else", "enum", "extern", "float",
    "for", "goto", "if", "inline", "int", "long", "nil", "NO", "register", "return", "self",
    "short", "signed", "sizeof", "static", "struct", "super", "switch", "typedef", "union",
    "unsigned", "void", "volatile", "while", "YES", "NSString", "NSArray", "NSDictionary",
    "NSSet", "NSNumber", "NSObject", "NSData", "NSError", "NSURL", "NSDate", "NSLog", "alloc",
    "init", "new", "copy", "mutableCopy", "retain", "release", "autorelease", "description",
    "count", "objectForKey", "setObject", "removeObject", "addObject", "length", "UTF8String",
];

const GROOVY: &[&str] = &[
    "abstract", "as", "assert", "break", "case", "catch", "class", "const", "continue", "def",
    "default", "do", "else", "enum", "extends", "false", "final", "finally", "for", "goto",
    "if", "implements", "import", "in", "instanceof", "interface", "native", "new", "null",
    "package", "private", "protected", "public", "return", "static", "strictfp", "super",
    "switch", "synchronized", "this", "throw", "throws", "trait", "transient", "true", "try",
    "var", "volatile", "while", "String", "Integer", "Long", "Double", "Float", "Boolean",
    "List", "Map", "Set", "Closure", "each", "collect", "findAll", "inject", "println",
    "print", "readLine", "File", "newReader", "text", "with", "withWriter", "json", "JsonSlurper",
    "JsonOutput", "Stage", "node", "sh", "bat", "pipeline", "steps", "echo",
];

/// Whole commands offered on an empty line: compile, run, test and the most
/// common package-manager invocations for every bundled language.
const COMMANDS: &[&str] = &[
    "cargo build --release",
    "cargo run",
    "cargo test",
    "cargo clippy",
    "cargo fmt",
    "rustc main.rs -O -o main",
    "gcc main.c -O2 -Wall -o main",
    "g++ main.cpp -O2 -Wall -o main",
    "clang main.c -O2 -Wall -o main",
    "make",
    "cmake -B build -DCMAKE_BUILD_TYPE=Release",
    "cmake --build build -j",
    "dotnet new console",
    "dotnet build -c Release",
    "dotnet run",
    "dotnet test",
    "dotnet publish -c Release -r linux-x64 --self-contained",
    "csc Program.cs",
    "mono Program.exe",
    "kotlinc Main.kt -include-runtime -d Main.jar",
    "java -jar Main.jar",
    "kotlinc-native Main.kt -o main",
    "./gradlew build",
    "./gradlew run",
    "gradle build",
    "gradle run",
    "lua main.lua",
    "luac -o main.luac main.lua",
    "luarocks install",
    "swift build -c release",
    "swift run",
    "swift test",
    "ruby main.rb",
    "bundle install",
    "bundle exec rspec",
    "rails server",
    "gem install",
    "dart run",
    "dart compile exe bin/main.dart -o main",
    "dart test",
    "dart pub get",
    "flutter run",
    "flutter build linux",
    "sbt compile",
    "sbt run",
    "sbt test",
    "scala-cli run Main.scala",
    "scalac Main.scala",
    "Rscript main.R",
    "R CMD build .",
    "perl main.pl",
    "cpanm --installdeps .",
    "elixir main.exs",
    "mix deps.get",
    "mix compile",
    "mix run",
    "mix test",
    "ghc Main.hs -O2 -o main",
    "runghc Main.hs",
    "cabal build",
    "cabal run",
    "stack build",
    "zig build-exe main.zig -O ReleaseFast",
    "zig build",
    "zig test main.zig",
    "nim c -d:release main.nim",
    "nim r main.nim",
    "nimble build",
    "julia main.jl",
    "julia --project=. -e 'using Pkg; Pkg.instantiate()'",
    "pwsh script.ps1",
    "nasm -f elf64 main.asm -o main.o",
    "ld main.o -o main",
    "as main.s -o main.o",
    "forge build",
    "forge test",
    "npx hardhat compile",
    "npx hardhat test",
    "clang -framework Foundation main.m -o main",
    "groovy main.groovy",
    "groovyc Main.groovy",
    "python3 main.py",
    "python3 -m venv .venv",
    "pip install -r requirements.txt",
    "pytest",
    "python3 -m http.server 8000",
    "node index.js",
    "npm install",
    "npm run dev",
    "npm run build",
    "npm test",
    "npx tsc --noEmit",
    "npx vite",
    "deno run -A main.ts",
    "bun run index.ts",
    "go build -o app .",
    "go run .",
    "go test ./...",
    "go mod tidy",
    "javac Main.java",
    "java Main",
    "mvn package",
    "mvn test",
    "php -S localhost:8000",
    "composer install",
    "php artisan serve",
    "sqlite3 database.db",
    "psql -f schema.sql",
    "mysql -u root -p",
    "sudo apt update",
    "sudo apt install",
    "tar -czf archive.tar.gz folder",
    "chmod +x script.sh",
    "./script.sh",
    "git status",
    "git add .",
    "git commit -m \"message\"",
    "git push",
    "docker build -t app .",
    "docker run --rm -it app",
    "docker compose up",
];

fn lexicon_slices(language: Language) -> &'static [&'static [&'static str]] {
    match language {
        Language::Html => &[HTML_TAGS, HTML_ATTRS, CSS, COMMON],
        Language::Css => &[CSS, HTML_TAGS, COMMON],
        Language::JavaScript => &[JAVASCRIPT, TYPESCRIPT, HTML_ATTRS, COMMON],
        Language::TypeScript => &[JAVASCRIPT, TYPESCRIPT, COMMON],
        Language::Python => &[PYTHON, COMMON],
        Language::Php => &[PHP, COMMON],
        Language::Java => &[JAVA, COMMON],
        Language::Rust => &[RUST, COMMON],
        Language::C => &[C, COMMON],
        Language::Cpp => &[C, CPP, COMMON],
        Language::Go => &[GO, COMMON],
        Language::Sql => &[SQL, COMMON],
        Language::Shell => &[SHELL, COMMON],
        Language::Json => &[JSON, COMMON],
        Language::Markdown => &[MARKDOWN, COMMON],
        Language::Toml => &[TOML, COMMON],
        Language::Yaml => &[YAML, COMMON],
        Language::CSharp => &[CSHARP, COMMON],
        Language::Kotlin => &[KOTLIN, COMMON],
        Language::Lua => &[LUA, COMMON],
        Language::Swift => &[SWIFT, COMMON],
        Language::Ruby => &[RUBY, COMMON],
        Language::Dart => &[DART, COMMON],
        Language::Scala => &[SCALA, COMMON],
        Language::R => &[R_LANG, COMMON],
        Language::Perl => &[PERL, COMMON],
        Language::Elixir => &[ELIXIR, COMMON],
        Language::Haskell => &[HASKELL, COMMON],
        Language::Zig => &[ZIG, COMMON],
        Language::Nim => &[NIM, COMMON],
        Language::Julia => &[JULIA, COMMON],
        Language::PowerShell => &[POWERSHELL, SHELL, COMMON],
        Language::Assembly => &[ASSEMBLY, C, COMMON],
        Language::Solidity => &[SOLIDITY, COMMON],
        Language::ObjectiveC => &[OBJECTIVE_C, C, COMMON],
        Language::Groovy => &[GROOVY, COMMON],
        Language::Plain => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_word_at_cursor() {
        let text = "let result = café";
        let cursor = text.chars().count();
        let word = word_at_cursor(text, cursor).unwrap();
        assert_eq!(word.prefix, "café");
        assert_eq!(word.start, text.chars().count() - 4);
    }

    #[test]
    fn ignores_dash_prefix_but_keeps_offset() {
        let text = "  -backg";
        let word = word_at_cursor(text, text.chars().count()).unwrap();
        assert_eq!(word.prefix, "backg");
        assert_eq!(word.start, 3);
    }

    #[test]
    fn offers_html_tags_and_document_words() {
        let text = "<div class=\"card\"></div>";
        let items = completions(Language::Html, "ca", text, text.chars().count(), 8);
        let texts: Vec<_> = items.iter().map(|item| item.text.as_str()).collect();
        assert!(texts.contains(&"card"));
        assert!(texts.contains(&"canvas"));
    }

    #[test]
    fn bootstrap_trigger_offers_the_full_page_and_readable_labels() {
        let items = snippet_completions("bs5", 8, Lang::En);
        assert_eq!(items.first().and_then(|item| item.label.as_deref()), Some("bs5"));
        assert!(items.iter().any(|item| item.label.as_deref() == Some("bs5:navbar")));
        assert!(items
            .iter()
            .all(|item| item.text.contains("<!DOCTYPE html>") || item.text.starts_with('<')));
        let narrowed = snippet_completions("bs5:", 8, Lang::En);
        assert!(narrowed.len() >= 4);
        assert!(narrowed
            .iter()
            .all(|item| item.label.as_deref().is_some_and(|label| label.starts_with("bs5:"))));
    }

    #[test]
    fn code_snippets_keep_their_body_in_portuguese() {
        let items = snippet_completions("py:def", 4, Lang::Pt);
        assert!(!items.is_empty());
        assert!(items[0].text.contains("def name(argument: str)"));
        assert!(items[0].text.contains("Short summary."));
        assert!(!items[0].text.contains("Nome"));
        assert_eq!(items[0].detail, "code");
        let rust = snippet_completions("rs:fn", 4, Lang::Pt);
        assert!(rust[0].text.contains("-> String"));
    }

    #[test]
    fn code_snippet_triggers_need_a_colon() {
        assert!(is_snippet_prefix("py:"));
        assert!(is_snippet_prefix("sql:join"));
        assert!(is_snippet_prefix("c:"));
        assert!(!is_snippet_prefix("py"));
        assert!(!is_snippet_prefix("card"));
        assert!(!is_snippet_prefix("cc"));
        assert!(is_code_trigger("ts:interface"));
        assert!(!is_code_trigger("bs5:card"));
    }

    #[test]
    fn every_snippet_trigger_is_unique() {
        let mut triggers: Vec<&str> = BOOTSTRAP_SNIPPETS
            .iter()
            .chain(TAILWIND_SNIPPETS)
            .chain(HTML5_SNIPPETS)
            .chain(CODE_SNIPPETS)
            .map(|(trigger, _)| *trigger)
            .collect();
        let total = triggers.len();
        triggers.sort_unstable();
        triggers.dedup();
        assert_eq!(triggers.len(), total, "duplicate snippet trigger");
        assert!(total >= 150, "snippet library shrank: {total}");
    }

    #[test]
    fn snippets_follow_the_portuguese_locale() {
        let items = snippet_completions("bs5:card", 4, Lang::Pt);
        assert!(!items.is_empty());
        assert!(items[0].label.as_deref().unwrap().contains("cartão"));
        assert!(items[0].text.contains("Título do cartão"));
    }

    #[test]
    fn snippet_triggers_are_unique_and_localized_pages_declare_pt_br() {
        for prefix in ["bs5:", "tw:"] {
            let items = snippet_completions(prefix, 200, Lang::En);
            let mut labels: Vec<_> = items
                .iter()
                .filter_map(|item| item.label.as_deref())
                .collect();
            let total = labels.len();
            labels.sort_unstable();
            labels.dedup();
            assert_eq!(labels.len(), total, "duplicate snippet trigger in {prefix}");
        }
        let page = snippet_completions("html5", 2, Lang::Pt);
        assert!(page[0]
            .text
            .contains("<html lang=\"pt-BR\">"));
    }

    #[test]
    fn tailwind_trigger_offers_utility_snippets() {
        let items = snippet_completions("tw", 8, Lang::En);
        assert_eq!(items.first().and_then(|item| item.label.as_deref()), Some("tw"));
        assert!(items.iter().any(|item| item.label.as_deref() == Some("tw:card")));
        assert!(items.iter().any(|item| item.detail == "tailwind"));
        let narrowed = snippet_completions("tw:", 50, Lang::En);
        assert!(narrowed.len() >= 10);
        assert!(narrowed
            .iter()
            .all(|item| item.label.as_deref().is_some_and(|label| label.starts_with("tw:"))));
    }

    #[test]
    fn offers_python_builtins() {
        let items = completions(Language::Python, "pri", "", 0, 8);
        let texts: Vec<_> = items.iter().map(|item| item.text.as_str()).collect();
        assert!(texts.contains(&"print"));
    }

    #[test]
    fn does_not_return_the_typed_word() {
        let items = completions(Language::JavaScript, "const", "const value", 5, 8);
        assert!(items.iter().all(|item| item.text != "const"));
    }

    #[test]
    fn prefix_matches_rank_before_mid_word_matches() {
        let items = completions(Language::Rust, "vec", "", 0, 12);
        assert_eq!(items.first().map(|item| item.text.as_str()), Some("Vec"));
        let items = completions(Language::Rust, "pus", "", 0, 12);
        assert!(items.iter().any(|item| item.text == "push"));
    }

    #[test]
    fn finds_mid_word_matches() {
        let items = completions(Language::JavaScript, "query", "", 0, 12);
        assert!(items.iter().any(|item| item.text == "querySelector"));
    }

    #[test]
    fn lexicons_cover_several_languages() {
        for language in [
            Language::Html,
            Language::Css,
            Language::JavaScript,
            Language::TypeScript,
            Language::Python,
            Language::Php,
            Language::Java,
            Language::Rust,
            Language::C,
            Language::Cpp,
            Language::Go,
            Language::Sql,
            Language::Shell,
            Language::Json,
            Language::Markdown,
            Language::Toml,
            Language::Yaml,
            Language::CSharp,
            Language::Kotlin,
            Language::Lua,
            Language::Swift,
            Language::Ruby,
            Language::Dart,
            Language::Scala,
            Language::R,
            Language::Perl,
            Language::Elixir,
            Language::Haskell,
            Language::Zig,
            Language::Nim,
            Language::Julia,
            Language::PowerShell,
            Language::Assembly,
            Language::Solidity,
            Language::ObjectiveC,
            Language::Groovy,
        ] {
            assert!(
                !completions(language, "s", "", 0, 5).is_empty(),
                "no suggestions for {language:?}"
            );
        }
    }

    #[test]
    fn offers_compile_commands_on_a_fresh_line() {
        let text = "car";
        let items = completions(Language::Rust, "car", text, text.chars().count(), 12);
        let texts: Vec<_> = items.iter().map(|item| item.text.as_str()).collect();
        assert!(texts.iter().any(|text| text.starts_with("cargo build")));
        assert!(texts.iter().all(|text| *text != "car"));
    }

    #[test]
    fn no_commands_mid_sentence() {
        let text = "let car";
        let items = completions(Language::Rust, "car", text, text.chars().count(), 12);
        assert!(items.iter().all(|item| item.detail != "command"));
    }
}

