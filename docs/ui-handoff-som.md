# TabJam — handoff: fonte do som e tirar o instrumento

Complemento do `HANDOFF.md`, para uma base que já implementa o redesign. Referência visual no canvas: **Escolher o som**, **Som: estados e regras** e **Popover de som**.

## 1. O que muda

1. **Botão "Som" no transporte**, à esquerda do grupo de velocidade. Abre um popover com três fontes:
   - **Original**: a gravação da música, a partir de um arquivo do usuário, com os instrumentos separados por IA.
   - **Tab (MIDI)**: o playback atual, sintetizado a partir da tab.
   - **Só metrônomo**: só o clique, seguindo o andamento da tab.
2. **Tirar instrumentos do som** nas fontes Original e Tab (MIDI). Por padrão, sai o instrumento da faixa que o usuário escolheu para tocar.
3. **Botão Metrônomo (M)** passa a significar "clique por cima da música". Em "Só metrônomo", fica ligado e travado.

Escuta, cursor e Highway não mudam: a nota esperada vem sempre da tab, seja qual for a fonte.

## 2. Botão "Som" (transporte, coluna da direita)

- Fica antes do grupo de velocidade, com 4 px de margem à direita. Mesma altura do grupo de velocidade (76).
- Raio 14, padding `0 12 0 14`, gap 12. Fundo `BG_0`, borda 1 px `LINE`. Aberto: fundo `BG_3` e borda 2 px `ACCENT`.
- Conteúdo em coluna:
  - overline "SOM";
  - fonte em `display(24)`: "Original", "Tab (MIDI)" ou "Só metrônomo";
  - resumo em `ui(13)` `TEXT_2`: "sem guitarra", "sem guitarra 1" ou "90 bpm, segue a tab".
- À direita, chevron de 16 em `TEXT_2`: para cima fechado, para baixo aberto.
- Com o resumo vazio (nada tirado), mostre "tudo no som".
- Teclas: **S** abre e fecha o popover. **Shift+S** passa para a próxima fonte sem abrir.

## 3. Popover de som

- Largura 420. A borda direita fica alinhada à borda direita do botão Som, 8 px acima do transporte.
- Fundo `BG_POPOVER`, borda 1 px `LINE_STRONG`, raio 16, sombra de popover. Esc ou clique fora fecha.
- **Cabeçalho (56):** "Som" em `heading()`, kbd "S" e botão fechar de 40.
- **Corpo:** padding 16, gap 16.

### 3.1 Tocar (fonte)

- Overline "TOCAR".
- Grade de 3 botões de rádio, gap 6, cada um com 76 de altura e raio 12. Ícone de 24 + nome em `ui_semibold(15)`. Ícones: onda (Original), teclas (Tab MIDI), metrônomo (Só metrônomo).
  - Selecionado: fundo `BG_3`, borda 2 px `ACCENT`, ícone `ACCENT`, texto `TEXT_1`.
  - Não selecionado: fundo `BG_2`, borda `LINE`, texto e ícone `TEXT_2`.
- Abaixo, uma linha `label()` `TEXT_2` com a descrição da fonte:
  - Original: "A gravação da música. A IA separa os instrumentos para você tirar o seu."
  - Tab (MIDI): "Som sintetizado a partir das faixas da tab."
  - Só metrônomo: "Só o clique, seguindo o andamento e as mudanças de tempo da tab."

### 3.2 Original

**Sem arquivo:** cartão com borda tracejada de 2 px `LINE_STRONG`, raio 12, conteúdo centralizado:
- "Escolha o áudio desta música" em `ui_semibold(17)`;
- "O TabJam não baixa músicas: use um arquivo seu (mp3, flac, wav, ogg). Arrastar para a janela também funciona." em `label()` `TEXT_2`;
- botão primário "Escolher arquivo…".

Soltar um arquivo de áudio na janela com a fonte Original selecionada também associa o arquivo à música.

**Separando (primeira vez):**
- Cartão `BG_2` com spinner de 20, "Separando os instrumentos…" e a porcentagem em `mono_bold(14)`.
- Barra de 6 px (`LINE` com preenchimento `ACCENT`).
- "Só na primeira vez; depois fica guardado. Enquanto isso, a gravação toca inteira."
- A lista "No som" aparece com alpha 0.45 e sem interação, com a dica "disponível ao terminar".

**Pronta:**
- Linha do arquivo (40, `BG_2`, raio 10): nome em `mono(13)` `TEXT_2` + botão "Trocar".
- Lista "No som" (§3.4) com as partes do separador: Guitarra, Baixo, Bateria, Voz, Teclado, Outros. Dica: "as duas guitarras saem juntas".
- Volumes (§3.5).
- **Sincronia com a tab:** stepper "− +40 ms +", passos de 10 ms, ajusta o atraso da gravação em relação ao cursor.

### 3.3 Tab (MIDI)

- Lista "No som" com uma linha por faixa da tab: Guitarra 1, Guitarra 2, Baixo, Bateria… Dica: "cada faixa da tab".
- Volumes (§3.5).

### 3.4 Lista "No som"

- Overline "NO SOM" + dica à direita em `ui(12)` `TEXT_3`.
- Cartão `BG_2`, raio 12, padding `2 12`. Linhas de 38 separadas por 1 px `BG_3`.
- Cada linha: nome em `ui_semibold(15)`, etiqueta "SUA FAIXA" (contorno `ACCENT`) na parte da faixa escolhida e switch de 44 × 26 à direita.
  - Ligado: a parte toca.
  - Desligado: nome em `TEXT_3`, riscado, e "fora" em `ui(13)` `TEXT_3` antes do switch.
- Abaixo do cartão: "Tirar sempre a faixa que eu escolher para tocar" + switch (ligado por padrão).
  - Ligado: trocar de faixa na faixa da música tira a parte correspondente do som e devolve a anterior.
  - Mexer à mão num switch da lista não desliga essa opção; a próxima troca de faixa reaplica a regra.

**Faixa escolhida → parte da gravação:** guitarra (qualquer uma) → Guitarra; baixo → Baixo; bateria → Bateria; voz → Voz; teclado/piano/órgão → Teclado; o resto → Outros.

### 3.5 Volumes

Sliders no padrão do painel da pedaleira (rótulo de 64, trilho, valor em `mono_bold(15)`):
- **Música** (Original e MIDI), padrão 85.
- **Clique** (todas as fontes), padrão 60; 80 em "Só metrônomo".

### 3.6 Só metrônomo

- **Acento no 1º tempo:** switch, ligado por padrão.
- **Subdivisão:** segmentado "Tempo / Colcheia".
- Volume **Clique**.
- O clique segue o mapa de andamento da tab (mudanças de tempo e de compasso), escalado pela velocidade. A contagem usa o mesmo clique.

## 4. Botão Metrônomo (M)

- **Original e MIDI:** liga e desliga o clique por cima da música, no volume "Clique". O rótulo de acessibilidade é "Metrônomo por cima da música (M)".
- **Só metrônomo:** aparece ligado (estilo de modo ligado) e não responde ao clique nem à tecla M. Tooltip: "Ligado pela fonte Só metrônomo".

## 5. Dados

Uma estrutura **por aba** (vai junto com o que cada aba já guarda e com a sessão salva). Configurações do clique são **globais**.

```rust
use std::collections::HashSet;
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum SoundSource {
    Original,
    #[default]
    Midi,
    ClickOnly,
}

/// Partes que o separador entrega.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Stem {
    Guitar,
    Bass,
    Drums,
    Vocals,
    Keys,
    Other,
}

/// Por aba / por música.
#[derive(Clone, Debug)]
pub struct SoundSettings {
    pub source: SoundSource,
    /// Arquivo do usuário para a fonte Original.
    pub audio_file: Option<PathBuf>,
    /// Atraso da gravação em relação à tab, em ms (passos de 10).
    pub sync_offset_ms: i32,
    /// Partes tiradas da gravação.
    pub removed_stems: HashSet<Stem>,
    /// Faixas da tab tiradas do MIDI (índice da faixa).
    pub removed_tracks: HashSet<usize>,
    /// Tirar automaticamente a parte da faixa escolhida.
    pub auto_remove_mine: bool,
    pub music_volume: f32,
    pub click_volume: f32,
    /// Clique por cima da música (botão M).
    pub click_over_music: bool,
}

impl Default for SoundSettings {
    fn default() -> Self {
        Self {
            source: SoundSource::Midi,
            audio_file: None,
            sync_offset_ms: 0,
            removed_stems: HashSet::new(),
            removed_tracks: HashSet::new(),
            auto_remove_mine: true,
            music_volume: 0.85,
            click_volume: 0.60,
            click_over_music: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ClickSubdivision {
    #[default]
    Beat,
    Eighth,
}

/// Global.
#[derive(Clone, Copy, Debug)]
pub struct ClickSettings {
    pub accent_downbeat: bool,
    pub subdivision: ClickSubdivision,
}
```

Separação em cache **por arquivo** (hash do conteúdo), não por aba. Fechar a aba não apaga as partes; trocar o arquivo dispara uma nova separação.

## 6. Comportamento do áudio

- **Original:** mixa as partes não tiradas e aplica `music_volume`. Antes da separação terminar, toca o arquivo inteiro. A mudança de velocidade sem alterar o tom vale para essa mixagem do mesmo jeito que para o MIDI. Seek, loop A–B e contagem funcionam igual, com `sync_offset_ms` aplicado.
- **Tab (MIDI):** igual ao atual, com as faixas de `removed_tracks` mudas.
- **Só metrônomo:** nenhuma música, só o clique gerado do mapa de andamento da tab.
- Trocar de fonte com a música tocando mantém a posição e não para o playback (crossfade curto, cerca de 50 ms).

## 7. Atalhos novos

| Tecla | Ação |
|---|---|
| S | abre / fecha o popover de som |
| Shift+S | próxima fonte (Original → Tab (MIDI) → Só metrônomo) |

## 8. Tokens (acrescente em `theme.rs`, módulo `size`)

```rust
/// Botão "Som" no transporte.
pub const SOUND_BUTTON_H: f32 = 76.0;
/// Popover de som.
pub const SOUND_POPOVER_W: f32 = 420.0;
pub const SOUND_SOURCE_CARD_H: f32 = 76.0;
pub const SOUND_PART_ROW_H: f32 = 38.0;
```

O `theme.rs` do pacote já vem com essas constantes.

## 9. Riscos e decisões técnicas em aberto

- **Separação de instrumentos:** precisa de um modelo local que entregue guitarra separada (por exemplo, a variante de 6 partes do Demucs: bateria, baixo, voz, guitarra, piano e outros). Verifique a licença e o desempenho no seu hardware, e se vai rodar via Python ou exportado para ONNX. Se o modelo escolhido não separar teclado, junte "Teclado" em "Outros".
- **Alinhamento gravação × tab:** é o ponto mais frágil. Uma tab do Songsterr nem sempre segue o andamento exato da gravação (rubato, andamento que deriva). O stepper de sincronia resolve só um deslocamento fixo. Se o cursor se perder ao longo da música, vai ser preciso alinhar por batidas (detecção de batidas + DTW contra o mapa de andamento da tab) e gerar um mapa tempo-da-tab → tempo-do-áudio.
- **Arquivo do usuário:** o design assume que o app não baixa áudio de lugar nenhum; ele só usa arquivos que o usuário já tem.
