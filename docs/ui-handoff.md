# TabJam — handoff do redesign de UI/UX

Especificação para implementar o redesign em Rust + egui. A referência visual é o canvas **TabJam — redesign** (artboards Mapa, Tablatura, Highway, Busca, Estados, Tokens, Componentes). Quando este documento e o canvas discordarem, **vale este documento**.

## 0. O pacote

| Arquivo | Onde vai | O que é |
|---|---|---|
| `theme.rs` | `src/theme.rs` | Tokens (cores, espaço, raios, tamanhos, movimento, tipografia), `install_fonts`, `apply`, projeção da highway. |
| `assets/fonts/*.ttf` | `assets/fonts/` na raiz do crate | Barlow Medium/SemiBold/Bold, Barlow Condensed SemiBold/Bold, JetBrains Mono Medium/Bold. Estáticas, sem eixos variáveis. |
| `assets/fonts/OFL-*.txt` | junto das fontes | Licenças OFL. Mantenha no repositório. |

- Compilado e testado com **egui 0.38** (`cargo test` e `cargo clippy` limpos). Em egui < 0.31, `CornerRadius` se chamava `Rounding` e os campos `*_corner_radius` eram `*_rounding`. Em egui < 0.38, `egui::Panel::top/bottom/left/right` eram `TopBottomPanel` e `SidePanel`.
- Na inicialização: `theme::install_fonts(ctx); theme::apply(ctx);` uma vez só.
- Use sempre os tokens de `theme::color`, `theme::size`, `theme::radius`, `theme::space` e `theme::text`. Não escreva cores hex soltas no código de UI.
- Notação deste documento: nomes em CAIXA ALTA (`ACCENT`, `BG_2`) são `theme::color::*`. `display(26)`, `ui(15)`, `ui_semibold(16)`, `ui_bold(17)`, `mono(12)` e `mono_bold(19)` são `theme::font::*` no tamanho indicado. `heading()`, `control()`, `label()`, `caption()`, `overline()`, `note()`, `time()`, `kbd()` e afins, sem número, são `theme::text::*`.

## 1. Princípios

1. **Duas cores com papel fixo.**
   - `ACCENT` (latão) marca a **posição** (cursor, playhead, nota atual), a **ação principal** (play, salvar) e a **seleção** (aba, preset escolhido).
   - `PRACTICE` (azul) marca **só os modos de prática ligados**: escuta, loop, esperar a nota, metrônomo e contagem. Nada mais é azul.
2. **Acerto e erro nunca só pela cor.** Acerto = `HIT` + ✓. Erro = `MISS` + ✗. As duas cores também diferem em claridade.
3. **Distância de 1 m, mãos ocupadas.** Alvo mínimo de 44 × 44. Transporte e modos com 48. Play com 80. Texto corrido a partir de 15 px. Nada abaixo de 12 px.
4. **Nada cobre o cursor.** Os overlays (lista de busca, popover de acorde, toast, faixa de erro) ficam fora da linha de leitura da tab, ou somem sozinhos.
5. **Sem gavetas.** Tudo que estava na gaveta de info virou região fixa (ver §11).

## 2. Estrutura da janela

Janela de referência 1920 × 1080. Medidas em px lógicos.

```
┌──────────────────────── Barra superior · 72 ────────────────────────┐
├──── Abas de músicas · 44 (só com 2+ músicas) ────┬─ Pedaleira · 440 ─┤
├────────────── Faixa da música · 64 ──────────────┤   (opcional)      │
│                 Área central                     │                   │
│          (tablatura OU highway)                  │                   │
├────────── Dock inferior · 220 (opcional) ────────┤                   │
├──────────────────────── Transporte · 140 ───────────────────────────┤
```

A ordem dos painéis importa: cada painel ocupa o que sobrou. Painel direito antes das abas e da faixa da música, para elas não passarem por baixo da pedaleira. O snippet abaixo compila com egui 0.38:

```rust
use crate::theme::{color, size};

fn ui(&mut self, ui: &mut egui::Ui) {
    let bar = |fill| egui::Frame::new().fill(fill).inner_margin(egui::Margin::symmetric(20, 0));

    egui::Panel::top("top_bar").exact_size(size::TOP_BAR_H).resizable(false)
        .frame(bar(color::BG_1)).show(ui, |ui| { /* §3 */ });

    egui::Panel::bottom("transport").exact_size(size::TRANSPORT_H).resizable(false)
        .frame(bar(color::BG_1)).show(ui, |ui| { /* §6 */ });

    if self.pedal_open {
        egui::Panel::right("pedal").exact_size(size::PEDAL_PANEL_W).resizable(false)
            .frame(egui::Frame::new().fill(color::BG_1)).show(ui, |ui| { /* §7 */ });
    }

    if self.bottom_dock.is_some() {
        egui::Panel::bottom("bottom_dock").exact_size(size::BOTTOM_DOCK_H).resizable(false)
            .frame(egui::Frame::new().fill(color::BG_1)).show(ui, |ui| { /* §9 */ });
    }

    if self.tabs.len() >= 2 {
        egui::Panel::top("song_tabs").exact_size(size::SONG_TABS_H).resizable(false)
            .frame(egui::Frame::new().fill(color::BG_1)
                .inner_margin(egui::Margin { left: 12, right: 12, top: 4, bottom: 0 }))
            .show(ui, |ui| { /* §4.1 */ });
    }

    egui::Panel::top("song_strip").exact_size(size::SONG_STRIP_H).resizable(false)
        .frame(bar(color::BG_0)).show(ui, |ui| { /* §4 */ });

    egui::CentralPanel::no_frame().frame(egui::Frame::new().fill(color::BG_0))
        .show(ui, |ui| { /* §5 */ });
}
```

- Separadores: linha de 1 px `LINE` entre barra superior e o resto, entre transporte e o resto, e à esquerda da pedaleira. Entre faixa da música e área central, use `LINE_FAINT`.
- **Modo foco (F):** esconde a barra superior e a faixa da música. O transporte fica. Esc ou F de novo volta.
- A pedaleira **empurra** a área central (não é overlay). A tablatura refaz a quebra de sistemas com a largura nova.

## 3. Barra superior (72)

Três colunas: `1fr | 640 | 1fr`. A busca fica **no centro exato da janela**, para a lista de resultados cair centralizada. Padding horizontal: 20 à esquerda, 16 à direita.

**Esquerda** (gap 20):
- Logo: quadrado 34 × 34, raio 8, `ACCENT`, com quatro traços `ON_ACCENT` de 2 px. Ao lado, "TabJam" em `display(26)`.
- **Vista** (controle segmentado): moldura `BG_0`, borda `LINE`, raio 12, padding 4, gap 4. Dois botões de 44 de altura: "Tablatura" e "Highway". Cada um tem ícone de 22, rótulo `control()` e um kbd ("1" / "2").
  - Selecionado: fundo `BG_3`, texto `TEXT_1`, ícone `ACCENT`.
  - Não selecionado: transparente, texto e ícone `TEXT_2`.

**Centro — busca:** pílula de 48 de altura e 640 de largura, fundo `BG_2`, borda 1 px `LINE`. Lupa de 22 em `TEXT_2`, campo `ui(18)`, placeholder "Buscar música ou artista". À direita, kbd "/".
- Com foco ou texto: borda 2 px `ACCENT` e botão "limpar" (círculo de 36, `BG_3`, ✗ em `TEXT_2`).
- O filtro de dificuldade **saiu da barra** e foi para o topo da lista (§8).

**Direita** (gap 6):
- **Chip da pedaleira**: 54 de altura, raio 12, fundo `BG_2`, borda 1 px `LINE`. Ícone de pedal 26. Overline "PEDALEIRA". Linha com ponto de 9 px + preset em `chip_value()` + estado em `label()`.

  | Estado | Ponto | Texto | Cor do texto |
  |---|---|---|---|
  | salvo | `HIT` | salvo | `TEXT_2` |
  | tuning automático | `HIT` | timbre da aba (preset "9D") | `TEXT_2` |
  | alterado | `WARN` | alterado | `WARN_TEXT` |
  | bypass | `TEXT_3` | bypass | `TEXT_2` |
  | desconectada | `TEXT_OFF` | desconectada (preset "—") | `TEXT_3` |

  Com o painel aberto: fundo `BG_3` e borda 2 px `ACCENT`. Clique ou P alterna o painel.
- Três botões de ícone, 44 × 44, transparentes, ícone `TEXT_2`: **Modo foco** (F), **Ajuda e atalhos** (?), **Preferências**.

## 4. Faixa da música (64)

Fundo `BG_0`. Padding 20/16. Gap 20.

- **Título** `heading()` e **artista** `ui(15)` em `TEXT_2`, empilhados. Largura máxima 300, com reticências. **Com 2+ músicas abertas, título, artista e o divisor somem** (o título está na aba).
- Divisor vertical de 1 × 36, `LINE`.
- **Faixas** como abas (role tab), 44 de altura, raio 8, gap 4. Cada aba tem um código (`G1`, `G2`, `B`, `BAT`) em `mono_bold(11)` dentro de uma etiqueta de raio 4, mais o nome em `ui_semibold(16)`.
  - Selecionada: fundo `BG_2`, texto `TEXT_1`, barra inferior de 3 px `ACCENT`; etiqueta com fundo `ACCENT` e texto `ON_ACCENT`.
  - Não selecionada: transparente, texto `TEXT_2`; etiqueta com fundo `BG_3` e texto `TEXT_2`.
  - Muitas faixas: rolagem horizontal; a aba selecionada sempre fica visível.
- **Direita** (gap 8, todos com 44 de altura, raio 10, fundo `BG_1`, borda `LINE`):
  - **Capo** — combo ("Capo" `TEXT_2` + valor em semibold + chevron).
  - **Tom** — stepper "Tom [−] 0 [+]" (botões de 34, valor em `mono_bold(15)`). Passos de meio tom.
  - Divisor.
  - **Mixer** e **Braço** — botões alternáveis com ícone de 20 e rótulo. Abrem o dock inferior (§9). Ligado = estilo de modo ligado.

## 4.1 Abas de músicas (44, só com 2+ músicas)

Uma música aberta = sem fila de abas. A partir da segunda, a fila aparece entre a barra superior e a faixa da música, **só na largura da área central** (a pedaleira fica ao lado). Fundo `BG_1`, padding `4 12 0`, abas alinhadas embaixo, gap 2.

**Aba:** altura 40 (`size::SONG_TAB_H`), largura ideal 252 (`SONG_TAB_W`), mínima 120 (`SONG_TAB_MIN_W`). Cantos de raio 10 só em cima. Padding `0 6 0 12`, gap 6.
- Conteúdo: indicador (opcional, 16) + "Título · Artista" numa linha só, com reticências. Título em `ui_semibold(15)`, artista em `ui(15)`. Depois, ✗ de 28 × 28 (raio 7, ícone 15).
- Tooltip com título e artista completos.

| Estado | Fundo | Contorno | Título | Artista | ✗ |
|---|---|---|---|---|---|
| Ativa | `BG_0` (emenda na faixa da música) | filete de 2 px `ACCENT` no topo | `TEXT_1` | `TEXT_2` | `TEXT_2` |
| Inativa | transparente | divisor de 1 px `LINE_FAINT` à direita | `TEXT_2` | `TEXT_3` | `TEXT_3` |
| Hover | `BG_2` | — | `TEXT_1` | `TEXT_3` | fundo `BG_3` e ícone `TEXT_1` no hover do ✗ |
| Arrastando | como a ativa | + sombra `0 8 20` preto a 60%, sobe 2 px | | | |

Indicadores antes do título:
- **Tocando:** três barrinhas `ACCENT` (3 × 8, 3 × 14, 3 × 10, gap 2). Só a aba ativa pode tocar.
- **Gerando timbre:** spinner de 16 (anel `LINE`, arco `TEXT_2`).
- **Timbre falhou:** círculo de 16 `WARN` com "!" `ON_ACCENT`. Hover explica; clique tenta de novo.

**Botão "+"** (36 × 36, raio 8, ícone `TEXT_2`) logo depois da última aba: nova aba (Ctrl+T), que abre a busca.

**Muitas abas:** encolhem até 120. Depois disso, a fila rola na horizontal, a aba ativa sempre fica visível e o ✗ só aparece na ativa e no hover.

**Comportamento:**
- Na busca, **Enter abre a música numa aba nova** e vai para ela. Se a música já estiver aberta, só vai para a aba dela. **Alt+Enter** troca a música da aba atual.
- Só a aba ativa toca. Trocar de aba **pausa** a música que estava tocando e guarda o estado dela. A nova aba **não** começa a tocar sozinha.
- Fechar a aba ativa leva para a da direita (ou para a da esquerda, se ela era a última). Com uma aba só, a fila some. Fechar a última volta para "Sem música".
- Arrastar reordena. Clique do meio fecha.
- Ao reabrir o app, **todas as abas voltam**, cada uma onde parou, com a mesma aba ativa (substitui "reabre a última música").

| Cada aba guarda | Vale para todas |
|---|---|
| Faixa escolhida | Vista (Tablatura ou Highway) |
| Posição na música | Escuta e entrada de áudio |
| Velocidade | Metrônomo e contagem |
| Loop A–B | Pedaleira e os 36 presets |
| Capo e tom | Painel e dock abertos ou fechados |
| Pontos e sequência da Highway | Acento e subdivisão do clique |
| Fonte do som, partes tiradas, arquivo e sincronia | |
| Timbre do tuning automático | |

**Tuning automático segue a aba ativa** (só com ele ligado; ver também §7.1):
1. Ao ativar uma aba, o TabJam grava no 9D o timbre guardado para aquela música, troca o pedal para o 9D e iguala o volume ao do preset anterior. O chip da barra mostra "9D · timbre da aba".
2. Se a música ainda não tem timbre, a IA gera um. A aba mostra o spinner e o pedal continua no preset que estava soando até ficar pronto. Dá para tocar nesse meio tempo.
3. Pronto: toast "Timbre de ‹música› no 9D", com o detalhe "‹música anterior› pausada em ‹tempo› · volume igualado" e o botão "Copiar para editar", que abre a pedaleira com a ação de copiar o 9D.
4. O 9D nunca é editado à mão (§7.1). O timbre de cada música é sempre o que a IA gerou.
5. A troca de timbre só é mandada ao pedal com o áudio parado, para não estalar.
6. Escolher o 9D liga o tuning automático; escolher qualquer outro preset desliga. Desligado, trocar de aba não mexe no pedal.

Guarde o timbre de cada música por ID do Songsterr, fora da sessão, para ele sobreviver ao fechamento da aba.

## 5. Área central

### 5.1 Tablatura

Padding 16/28. Gap 20 entre os blocos.

**Linha de informação (28):** etiqueta da seção atual (fundo `ACCENT`, texto `ON_ACCENT`, `overline()` 13), depois "♩ = 120 · tocando a 90", "Afinação padrão" e "4/4" em `ui(15)` `TEXT_2`, separados por "|" em `LINE`. À direita, dica em `caption()` `TEXT_3`: "Ctrl + rolar: zoom · clique numa batida para ir até ela".

**Sistema** (cada linha da partitura), constantes em `size::TAB_*`:
- Altura 196, raio 12. O **sistema atual** tem fundo `BG_1` e contorno interno de 1 px `LINE`; os outros, fundo `BG_0`. O sistema atual sobe para o topo.
- Calha esquerda de 52 com os nomes das cordas (e B G D A E) em `kbd()` `TEXT_3`, alinhados às linhas.
- Linhas: 6, de 1 px `LINE_STRONG`. A primeira em y = 44, espaçamento 22.
- Barras de compasso: 2 px `LINE_BAR`, de y = 44 a y = 155.
- Acima de cada compasso, em y = 4: número do compasso em `kbd()` `TEXT_3` + nome do acorde em `display(21)` com sublinhado pontilhado (hover mostra o diagrama).
- **Trastes**: `tab_fret()`, centralizados na linha, com fundo da cor do sistema e padding horizontal de 4 para "cortar" a linha.
  - Já tocadas (sistema atual, antes do cursor): `TEXT_PLAYED`.
  - Na batida atual: pílula `ACCENT` com texto `ON_ACCENT`, raio 5.
  - Futuras: `TEXT_1`.
- **Compasso atual**: retângulo `ACCENT_TINT`, raio 6, de y = 36 a y = 162.
- **Cursor**: barra de 3 px `ACCENT`, de y = 30 a y = 170, com brilho (repita a barra com 6–10 px de largura em `ACCENT_GLOW` com alpha decrescente; não precisa de blur).
- **Ritmo**: hastes de 2 × 16 em y = 162, `LINE_BAR`. Colchetes de 4 px em y = 175 ligando pares de colcheias.
- **Técnicas**, em `TEXT_2` com traço de 2 px:
  - hammer-on/pull-off: arco acima das duas notas + "h"/"p" em `display(14)`;
  - slide: segmento diagonal entre as notas;
  - vibrato: onda acima da nota;
  - palm mute: "P.M." em `overline()` + linha tracejada sobre a extensão;
  - let ring: "let ring" + tracejado;
  - bend: seta curva com valor ("½", "1");
  - harmônico: traste entre "<>".
- **Bateria**: pauta de percussão com as mesmas regras de cursor, compasso atual e cores.
- **Interações:** clique numa batida faz seek. Ctrl + rolar dá zoom (escala tudo, inclusive a geometria acima). Hover num acorde abre o popover.

**Popover de acorde:** 176 de largura, fundo `BG_2`, borda `LINE_STRONG`, raio 12, sombra de popover.
- Nome do acorde em `display(26)` + posição em `label()` `TEXT_2` ("pestana na 1ª casa").
- Diagrama 120 × 100: pestana de 4 px `TEXT_1`, trastes `LINE_BAR`, cordas `TEXT_3`.
- Dedos: círculos de 20 em `ACCENT` com número `ON_ACCENT` 12 bold. A pestana é uma pílula `ACCENT` com "1".
- Rodapé com E A D G B e em `kbd()`.
- Aparece à direita do nome do acorde e nunca cobre a batida atual.

### 5.2 Highway

Palco de referência de 1000 × 720 (`size::HW_STAGE`), centralizado na área central. Escale o palco junto com a área. Use `theme::highway` para a projeção: `z` = 0 na linha de acerto e 1 no horizonte; `scale(z) = 1/(1 + 3.2·z)`.

- **Piso:** polígono de `z = −0.04` a `z = 1`, preenchido de `#201D1A` (embaixo) a `#141312` (em cima), com cor por vértice. Os 40 px de cima ficam cobertos por um degradê de `BG_0` para transparente (180 px).
- **Pistas:** 6, da esquerda para a direita: E A D G B e (`color::LANES`). Fundo de cada pista com a cor da corda em alpha 0.045. Na pista que acertou: degradê da cor em 0.32 (na linha) até 0.04 (no meio do caminho), durante `motion::HIT_FLASH`.
- **Divisores:** 7 polígonos `LINE`, com 2.4 px na linha e 0.8 px no horizonte.
- **Batidas:** linhas horizontais a cada 0.1125 de `z`. Batida: 1 px `LINE_FAINT`. Início de compasso: 2 px `LINE_STRONG`.
- **Linha de acerto:** y = 600, 4 px `TEXT_1` a 90%. Alvos por pista: retângulo de 44 de altura com largura de 80% da pista, raio 10, borda 3 px da cor da corda, fundo `BG_0` a 60%. Ao soar: fundo na cor da corda, brilho e o traste em `mono_bold(26)` `BG_0`. Abaixo, o nome da corda em `mono_bold(17)` na cor.
- **Notas:** retângulo na cor da corda, largura `note_width(z)`, altura `44·scale(z)`, raio `max(3, 9·scale)`. Traste em `mono_bold(max(11, 26·scale))` `BG_0`. Sombra de 2 px para baixo, preto a 35%.
  - Notas longas: cauda de 22% da largura, cor da corda a 45%, seguindo a perspectiva.
  - Acordes: várias notas no mesmo `z`.
- **HUD:**
  - Esquerda (28, 20): "Acertos" (ponto `HIT`), "Erros" (quadrado `MISS`) e "Sequência", cada um com `overline()` e número `display_l()`. A sequência vai em `ACCENT`.
  - Direita: "Pontos" + número em `display(52)`; multiplicador "x1"–"x4" em `display(40)` `ACCENT`, numa caixa de 72 × 56 com borda 2 px `ACCENT`; 4 pips de 22 × 8 (acesos em `ACCENT`, apagados em `LINE`); legenda "x4 em N notas".
  - Topo central: pílula `BG_1` com seção (`overline()` `ACCENT`) + "compasso 6 de 48 · Solo em 4 compassos".
  - Julgamento: à direita do piso, na altura da linha. "Perfeito" e "Ótimo" em `HIT`, "Bom" em `TEXT_1`, "Errou" em `MISS`, todos em `display(44)`. Abaixo, os pontos (+300) em `mono_bold(18)` `ACCENT`. Fica 600 ms e desaparece.
- **Esperar a nota:** a highway para com a próxima nota sobre a linha e a pista dela pulsando. O transporte mostra o modo ligado.

### 5.3 Overlays da área central

- **Toast** (canto inferior direito, 24/20 de margem): fundo `BG_2`, borda `LINE_STRONG`, raio 12, sombra de popover. Ícone num círculo de 28 com a cor do tipo a 20%. Título em `ui_semibold(16)`, detalhe em `label()` `TEXT_2`, ação opcional (botão secundário de 36). Some em 4 s; erro só some quando resolvido. Substitui a antiga mensagem de status da barra do player.
- **Faixa de erro de rede:** colada no topo da área central, fundo `ALERT_BG`, borda inferior `ALERT_LINE`. Ícone de wifi cortado em `MISS`, título em `ui_semibold(16)`, detalhe em `label()` `ALERT_TEXT_2` e botão "Tentar de novo".

## 6. Transporte (140)

Duas linhas.

### 6.1 Seek (44)
Padding `4 24 0`. Tempo atual em `time()` `TEXT_1`, alinhado à direita em 48 px. Depois a barra. Depois a duração em `time()` `TEXT_2`.

- A barra é dividida **por seção** da música, com 3 px entre segmentos. Cada segmento tem largura proporcional à duração.
- Rótulo da seção acima (`overline()` 13). A seção atual fica em `ACCENT`, as outras em `TEXT_3`.
- Trilho de 8 px (12 no hover) `LINE`, raio 4. Parte tocada em `ACCENT`.
- Playhead: círculo de 18 `ACCENT` com anel de 3 px `BG_1`. Arrastando: 26.
- Hover mostra o tempo numa etiqueta `TEXT_1` sobre `BG_1`.
- **Loop A–B:** retângulo sobre o trilho, borda 2 px `PRACTICE`, fundo `PRACTICE_TINT`, raio 5. "A" e "B" em `mono_bold(10)` `PRACTICE` embaixo das bordas. Arrastar as bordas ajusta. Shift + arrastar na barra cria um loop novo.
- **Mapa de seções:** é esta própria barra. Clique no rótulo pula para o início da seção.

### 6.2 Controles (96)
Grid `1fr | auto | 1fr`, gap 24, padding `0 24 6`. O play cai no centro exato.

**Esquerda — Escuta.**
- Botão de 70 de altura, raio 12, fundo `BG_2`. Ícone de onda de 26, "Escuta" em `ui_semibold(17)`, medidor de 16 segmentos de 6 × 12 (gap 2, `color::meter_segment`) e "Entrada 1 · canal L ▾" em `caption()` `TEXT_2`.
  - Ligado: borda 2 px `PRACTICE` e ícone `PRACTICE`.
  - Desligado: borda 1 px `LINE`, ícone `TEXT_3`, título "Escuta desligada".
  - Clique no corpo alterna a escuta. Clique no "▾" abre o combo de entrada e canal.
- Caixas **Tocada** e **Esperada**: 96 × 70, fundo `BG_0`, raio 12, `overline()` + nota em `note()`. Entre elas, o indicador de 38:

  | Estado | Borda da "Tocada" | Indicador | Nota tocada |
  |---|---|---|---|
  | Acerto | 2 px `HIT` | círculo `HIT` com ✓ `ON_HIT` | `TEXT_1` |
  | Erro | 2 px `MISS` | círculo `MISS` com ✗ `ON_MISS` | `TEXT_1` (mostra a nota errada) |
  | Sem sinal | 1 px `LINE` | círculo tracejado `LINE` | "—" `TEXT_OFF`; subtítulo "Sem sinal na entrada 1" |
  | Desligada | 1 px `LINE` | círculo tracejado `LINE` | "—" `TEXT_OFF`; esperada "—" |

**Centro.** Gap 10. Botões de modo e de passo têm 66 de largura: caixa de 48 com raio 12 e legenda `caption()` embaixo.
- **Loop** (L) — modo.
- **Compasso anterior** (←) — passo.
- **Play / pausa** (espaço) — círculo de 80 `ACCENT`, ícone de 34–36 `ON_ACCENT`, halo de 6 px `ACCENT_HALO`, margem lateral de 6.
- **Próximo compasso** (→) — passo.
- **Esperar** (W) — modo. **Só na Highway.** Na Tablatura fica desabilitado.

**Direita.** Gap 10, alinhado à direita.
- **Som:** botão de 76 de altura com a fonte do som ("Original", "Tab (MIDI)", "Só metrônomo") e o que foi tirado. Abre o popover de som. Especificação completa em `HANDOFF-som.md`.
- **Velocidade:** grupo de 76 de altura, fundo `BG_0`, borda `LINE`, raio 14. Botões − e + de 44 (`BG_2`, raio 10). No meio, coluna de 100 com overline "VELOCIDADE", valor em `display(36)` ("75%") e "90 de 120 bpm" em `mono(12)` `TEXT_2`. Passo de 5%, de 25% a 100%. Setas ↑ ↓ também mudam. Duplo clique no valor volta a 100%.
- **Metrônomo** (M) — modo: clique por cima da música. Em "Só metrônomo", fica ligado e travado.
- **Contagem** (C) — modo, com "1·2·3" em `display(19)` no lugar do ícone. Ligado = contagem antes de tocar (count-in).

**Estilos do botão de modo:**

| Estado | Fundo | Borda | Ícone | Legenda |
|---|---|---|---|---|
| Normal | `BG_2` | 1 px `LINE` | `TEXT_1` | `TEXT_2` |
| Hover | `BG_3` | 1 px `LINE_STRONG` | `TEXT_1` | `TEXT_1` |
| Ligado | `PRACTICE_TINT` | 2 px `PRACTICE` | `PRACTICE` | `TEXT_1` |
| Desabilitado | `BG_1` | 1 px tracejado `LINE` | `TEXT_OFF` | `TEXT_OFF` |

Os botões de passo usam as linhas Normal e Hover; pressionado = fundo `LINE`.

## 7. Pedaleira (painel direito, 440)

Coluna: cabeçalho de 64, corpo com rolagem (padding 18/20, gap 18) e rodapé de 68.

**Cabeçalho:** "Pedaleira" em `heading()`. Abaixo, ponto de 8 + "M-Vave Tank-G · USB" (ponto `HIT`) ou "Desconectada" (ponto `TEXT_OFF`). Botão fechar de 44 (P).

**Corpo, em ordem:**
1. **Tocando agora:** cartão `BG_2`, raio 14, padding 14/16.
   - Overline + preset em `display_xl()` + estado (ponto de 9 + texto `ui_semibold(15)`).
   - À direita, switch **Bypass** de 56 × 32 com legenda de 13.
   - Estado **alterado**: texto "Alterado, não salvo" `WARN_TEXT` e, abaixo, dois botões de 44 lado a lado: "Salvar em 1A" (primário) e "Descartar mudanças" (secundário).
   - Estado **bypass**: o preset fica `TEXT_OFF` e riscado. Texto "Bypass: som limpo". Switch ligado. A cadeia de efeitos e o editor ficam com alpha 0.4.
2. **Presets:** overline "PRESETS" + legenda "■ soando □ selecionado" em `caption()` `TEXT_3`.
   - Grade de 9 colunas (bancos 1–9) × 4 linhas (A–D) com **os 36 presets**. Células de 40 de altura, gap 5, raio 7, rótulo "1A" em `display(17)`.
   - Normal: fundo `BG_2`, borda `LINE`.
   - Soando: fundo `ACCENT`, texto `ON_ACCENT`, sem borda (em bypass, fundo `TEXT_OFF`).
   - Selecionado: fundo `BG_3`, borda 2 px `ACCENT`.
   - Soando e alterado: ponto de 6 no canto superior esquerdo, cor `#C2410C`.
   - O slot do tuning automático (9D) tem a etiqueta "IA" de 9 px em `PRACTICE` no canto superior direito.
   - Clique seleciona. Duplo clique troca para o preset (manda para o pedal).
   - Ações abaixo, dois botões secundários de 44 com o alvo escrito: "Trocar para 2C" e "Salvar 1A em 2C". Ficam escondidos quando o selecionado é o mesmo que está soando.
3. **Cadeia de efeitos:** overline + grade de 6 (GATE, AMP, MOD, DLY, REV, CAB). Células de 54, raio 8, nome em `display(17)`, status "ligado" (`HIT`) ou "desligado" (`TEXT_3`) em 11 semibold. Efeito desligado tem o nome em `TEXT_3`. Selecionado: fundo `BG_3` e borda 2 px `ACCENT`.
   - **Editor** do efeito selecionado (só um aberto por vez): cartão `BG_2`, raio 12.
   - Cabeçalho: nome em `display(20)`, combo de modelo e switch pequeno (48 × 28) liga/desliga.
   - Um slider por parâmetro, em linhas de 26: rótulo de 72 em `ui(15)`, trilho de 6 `LINE` com preenchimento `ACCENT`, polegar de 20 `TEXT_1` e valor em `mono_bold(15)` alinhado à direita (30). Mudanças vão **ao vivo** para o pedal.
4. **Tuning automático:** cartão com borda `LINE`, raio 12. Título em `ui_semibold(16)`, descrição em `ui(14)` `TEXT_2` ("A IA sugere um timbre para cada música, grava no 9D e iguala o volume ao do preset anterior.") e switch pequeno à direita.

**Rodapé:** "Backup dos 36 presets" em `label()` `TEXT_2` + botões secundários de 40: "Exportar" e "Restaurar". Desabilitados sem pedal.

**Desconectada:** o corpo vira estado vazio centralizado:
- ícone de pedal cortado (64, `TEXT_OFF`);
- "Pedaleira desconectada" em `title()`;
- texto em `ui(16)` `TEXT_2`: "Ligue a Tank-G no USB. O TabJam conecta sozinho quando ela aparecer; a tablatura e o playback continuam funcionando.";
- botão primário "Procurar de novo".

### 7.1 O 9D é do tuning automático

O slot 9D é reservado. Ele sempre guarda o timbre automático da aba ativa e **não pode ser editado à mão**.

- **Ligar e desligar:** o switch "Tuning automático" e o 9D andam juntos. Escolher o 9D na grade (ou ligar o switch) liga o modo e grava o timbre da aba ativa no 9D. Escolher outro preset (ou desligar o switch) desliga.
- **Texto do cartão:** "Ligado, o pedal fica no 9D com o timbre que a IA fez para a aba ativa, no mesmo volume do preset anterior. Escolher outro preset desliga; escolher o 9D liga."
- **Herói:** "9D" + "Automático · ‹música da aba›" com ponto `HIT`. O 9D nunca mostra "alterado".
- **Grade:** a célula 9D tem a etiqueta "IA". A legenda ganha "IA = automático".
- **Editor de efeitos com o 9D soando:** mostra os valores, mas fica travado. Cabeçalho e sliders com alpha 0.5 e sem interação. No topo do cartão vai um aviso (fundo `BG_1`, borda `LINE`, raio 9, cadeado de 18 em `TEXT_2`, texto `label()` `TEXT_2`): "O 9D é do tuning automático: só leitura. Para mexer, copie para outro preset e ajuste lá." Mudar o pedal fisicamente também não altera o 9D salvo; se o pedal reportar mudança, o app regrava o timbre da aba.
- **Ações:** o 9D nunca é alvo de "Salvar em…" (a célula fica desabilitada como alvo). Com o 9D soando, o segundo botão vira **"Copiar 9D para ‹selecionado›"**. Se o alvo tiver conteúdo, usa a confirmação inline de substituição. Depois de copiar, o pedal troca para a cópia e o tuning automático desliga. A cópia é um preset comum.
- **Backup:** "Restaurar" não sobrescreve o 9D. Ele é regravado pelo tuning automático na próxima vez que for ativado.
- **Chip da barra:** "9D · timbre da aba".

**Confirmações inline** (substituem diálogos):
- Cartão `BG_2`, borda `LINE_STRONG`, raio 12, no lugar da ação. Exemplo: "Salvar 1A em 2C?" + "O que está no 2C hoje será substituído." + botões "Substituir 2C" (fundo `MISS`, texto `ON_MISS`) e "Cancelar".
- Use o mesmo padrão para "Restaurar" do backup.

## 8. Busca (lista sobre a área central)

- Abre com / ou clique na pílula. Esc fecha.
- Véu `SCRIM` sobre tudo abaixo da barra superior.
- Lista de 680 de largura, centralizada sob a pílula, a 66 do topo. Fundo `BG_POPOVER`, borda `LINE_STRONG`, raio 16, sombra de popover.
- **Topo:** overline "DIFICULDADE" + segmentado Todas / Iniciante / Intermediário / Avançado (botões de 34, fundo `BG_0`, selecionado `BG_3`) + contagem de resultados à direita em `label()` `TEXT_3`.
- **Itens:** 72 de altura mínima, raio 10, padding 10/12.
  - Título em `ui_semibold(18)` + artista em `ui(15)` `TEXT_2`.
  - Resumo dos instrumentos em etiquetas de 13 semibold (`TEXT_2` sobre `#2A2622`): "2 guit", "baixo", "bat". Isso substitui o antigo "6g 1b bat".
  - Dificuldade: 8 pontos de 9 px, gap 3, acesos `ACCENT` e apagados `LINE`.
  - Música já aberta numa aba: etiqueta "EM ABA" com contorno `ACCENT`. Enter vai para a aba dela em vez de abrir outra.
  - Foco de teclado ou hover: fundo `BG_3`, com o anel de foco (§10).
- **Sem texto:** a lista mostra "Recentes", cada item com ✗ (40 × 40) para esquecer.
- **Rodapé:** "↑ ↓ navegar · Enter abre em nova aba · Alt+Enter troca nesta aba · Esc fechar" e "Busca no Songsterr" em `caption()` `TEXT_3`.
- **Sem rede:** "Não deu para buscar agora" + "Suas recentes estão salvas e abrem sem rede:" + a lista de recentes.

## 9. Dock inferior (220, futuro)

- Um por vez, aberto pelos botões **Mixer** e **Braço** da faixa da música. Fechado, devolve a altura para a área central.
- **Mixer:** uma coluna por faixa, com volume, mudo e solo.
- **Braço:** braço da guitarra seguindo a nota atual, nas cores das cordas.
- **Preferências e ajuda:** janelas (`egui::Window`) com o estilo de popover, abertas pela barra superior.

## 10. Componentes e estados

Foco de teclado em todos: anel de 2 px `ACCENT`, 2 px afastado do controle (desenhe dois retângulos arredondados: um `BG_DEEP` de 2 px e um `ACCENT` de 2 px).

| Componente | Normal | Hover | Ativo / ligado / selecionado | Desabilitado |
|---|---|---|---|---|
| Botão primário (48, raio 10, `ui_bold(17)`) | `ACCENT` / `ON_ACCENT` | `ACCENT_HOVER` | `ACCENT_PRESS` + sombra interna de 2 px | `BG_3` / `TEXT_OFF` |
| Botão secundário (44, raio 10) | `BG_2`, borda `LINE` | `BG_3`, borda `LINE_STRONG` | `LINE`, borda `LINE_BAR` | `BG_1`, borda `LINE_FAINT`, `TEXT_OFF` |
| Play (80) | `ACCENT`, halo de 6 a 14% | `ACCENT_HOVER`, halo de 8 a 22% | `ACCENT_PRESS`, halo de 4 | `BG_3`, ícone `TEXT_OFF`, sem halo |
| Botão de modo | ver §6.2 | | | |
| Switch (56 × 32 / 48 × 28) | trilho `LINE`, polegar `TEXT_1` à esquerda | trilho `LINE_STRONG` | trilho `ACCENT`, polegar à direita | trilho `BG_2`, polegar `TEXT_OFF` |
| Aba | transparente, `TEXT_2` | `BG_1`, `TEXT_1` | `BG_2`, `TEXT_1`, barra de 3 px `ACCENT` | `TEXT_OFF` |
| Combo (44, raio 10) | `BG_1`, borda `LINE` | `BG_2`, borda `LINE_STRONG` | aberto: `BG_2`, borda 2 px `ACCENT`, chevron para cima, lista em popover | `BG_1`, borda `LINE_FAINT`, `TEXT_OFF` |
| Slider | trilho `LINE`, preenchimento `ACCENT`, polegar `TEXT_1` | + anel de 6 px `ACCENT` a 25% | polegar `ACCENT`, anel de 8 a 30%, valor em balão `TEXT_1` | trilho e polegar `LINE_STRONG`, texto `TEXT_OFF` |
| Seek bar | ver §6.1 | trilho de 12 + tempo | playhead de 26 + tempo | trilho vazio `LINE`, sem playhead |
| Item de resultado | transparente | `BG_3` + anel de foco | aberto: `BG_2` + "ABERTA" | alpha 0.6, `TEXT_3`, "Precisa de rede" |
| Medidor de nível | silêncio: todos `BG_3` | normal: até 11 segmentos `TEXT_1` | quente: 12–14 em `ACCENT` | clip: 15–16 em `MISS` + "Clip: baixe o volume do pedal" |

Os widgets padrão do egui (botão, combo, slider, campo de texto) já saem com esses estados via `theme::apply`. Os customizados (play, botão de modo, chip da pedaleira, seek, medidor, abas de faixa, grade de presets, itens de resultado) precisam ser desenhados com o `Painter`, usando a tabela acima.

## 11. Estados da janela

| Estado | O que muda |
|---|---|
| **Sem música** | Área central: círculo de 72 com ícone de tab `ACCENT`, "Nenhuma música aberta" (`title()`), "Busque uma música ou volte a uma recente.", botão primário "Buscar música /" e lista de até 3 recentes (520 de largura, itens de 56 com ✗). Faixa da música vazia. Transporte desabilitado. |
| **Carregando** | Spinner (arco `ACCENT` sobre anel `LINE`) + "Baixando a tablatura do Songsterr…" + música e faixa em `TEXT_2` + "Cancelar". Barra de progresso de 6 px. Dois sistemas-esqueleto (`#161513` com linhas e blocos `LINE_FAINT`). |
| **Tocando** | Cursor andando, compasso atual aceso, play mostra pausa. |
| **Várias músicas** | Fila de abas aparece (§4.1); título sai da faixa da música. Com o tuning automático, o chip mostra "9D · timbre da aba". |
| **Escutando** | Ver tabela de §6.2. Na highway, a pista acende no acerto e aparece o julgamento. |
| **Contagem** | 5 s antes da highway. Véu `BG_DEEP` a 55% sobre a highway. Anel de 210 (6 px `LINE`, arco do progresso em `ACCENT`) com o número em `count_in()` `ACCENT`. "Prepare-se · começa no compasso 1" + 4 pontos de 18 (batidas passadas em `ACCENT`) + "Espaço pausa · Esc cancela". |
| **Pedal desconectado** | Chip "—" + "desconectada". Painel no estado vazio (§7). |
| **Bypass** | Chip "bypass". Painel conforme §7. |
| **Preset alterado** | Chip com ponto `WARN` + "alterado". Painel com "Salvar em 1A" e "Descartar mudanças". Nunca acontece no 9D. |
| **Pedal no 9D (automático)** | Chip "9D · timbre da aba". Painel conforme §7.1: editor travado, "Copiar 9D para…". |
| **Erro de rede** | Faixa de erro (§5.3). Busca no estado sem rede (§8). A música aberta continua tocando. |

## 12. Atalhos

| Tecla | Ação |
|---|---|
| Espaço | tocar / pausar |
| ← → | compasso anterior / próximo |
| ↑ ↓ | velocidade ±5% |
| L | loop do trecho |
| W | esperar a nota (Highway) |
| E | escuta |
| M | metrônomo |
| C | contagem |
| 1 / 2 | Tablatura / Highway |
| / | buscar |
| P | pedaleira |
| B | bypass |
| F | modo foco |
| ? | ajuda e atalhos |
| S | abre / fecha o popover de som |
| Shift+S | próxima fonte do som |
| Ctrl+T | nova aba (abre a busca) |
| Ctrl+W | fecha a aba |
| Ctrl+Tab / Ctrl+Shift+Tab | próxima / anterior aba |
| Ctrl+1 … 9 | vai para a aba N |
| Ctrl+Shift+T | reabre a última aba fechada |
| Esc | fecha o que estiver aberto (lista, popover, painel, foco) |

Atalhos de uma letra não disparam com o foco num campo de texto.

## 13. Do layout antigo para o novo

| Antes | Agora |
|---|---|
| Seletor de vista à esquerda da barra superior | Segmentado "Tablatura / Highway" à esquerda da barra (teclas 1/2) |
| Filtro de dificuldade ao lado da busca | Topo da lista de busca |
| Aba pendurada para recolher a barra superior | Modo foco (F) |
| Gaveta de info › FAIXA | Abas na faixa da música |
| Gaveta de info › ESCUTA | Bloco fixo à esquerda do transporte |
| "Tocar escutando" + seletor de entrada no player | Modo "Esperar" (W) no centro; entrada no "▾" do bloco Escuta |
| Mensagem de status à direita do player | Toast na área central |
| Ícone de pedaleira à direita do player | Chip da pedaleira na barra superior, com preset e estado |
| Painel da pedaleira sobre a tab | Painel fixo à direita que empurra a área central |
| Abas Banco 1–9 + Preset A–D | Grade 9 × 4 com os 36 presets |
| 6 blocos de efeito abertos | Cadeia de 6 + um editor aberto por vez |
| Confirmação inline de salvar/trocar | Mantida, com o alvo escrito no botão |
| Uma música por vez; reabre a última | Abas de músicas (§4.1); reabre todas as abas |
| Tuning automático por música aberta | Segue a aba ativa (§4.1); 9D travado, editar só copiando (§7.1) |

## 14. Pendências

- **Parâmetros reais da Tank-G.** O mockup usa Ganho, Graves, Médios, Agudos, Presença e Volume no AMP, e "[modelo do amp]" no combo. Troque pelos nomes, faixas e quantidade reais de cada bloco.
- **Firmware** no cabeçalho do painel: o mockup mostra só "M-Vave Tank-G · USB". Acrescente a versão se o protocolo informar.
- **Dados de exemplo:** os nomes de músicas e artistas do canvas são fictícios.
- **Abas de músicas, dock inferior, mixer, braço, capo, tom, loop, metrônomo, contagem, preferências e ajuda** são funções novas: o layout já reserva o lugar, mas a lógica ainda não existe.
