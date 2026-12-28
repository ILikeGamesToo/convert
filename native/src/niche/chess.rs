// SPDX-License-Identifier: GPL-2.0-or-later

//! Chess notation: PGN and FEN conversion, plus the ASCII board text target.
//!
//! The rules and legal-move generation come from the pure-Rust `chess` crate
//! (MIT); PGN parsing, SAN output and the ASCII board follow the website's
//! `chessjs` handler.

use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::shared::output_name;
use chess::{Board, BoardStatus, ChessMove, Color, File, MoveGen, Piece, Square};
use std::str::FromStr;

fn chess_error(message: impl Into<String>) -> ConvertError {
    ConvertError::Chess(message.into())
}

struct ParsedGame {
    headers: Vec<(String, String)>,
    moves: Vec<String>,
    board: Board,
    halfmove: u32,
    fullmove: u32,
    result: String,
}

fn normalize_fen(text: &str) -> String {
    let fields: Vec<&str> = text.split_whitespace().collect();
    let mut fields: Vec<String> = fields.into_iter().map(str::to_owned).collect();
    while fields.len() < 6 {
        fields.push(match fields.len() {
            4 => "0".to_owned(),
            5 => "1".to_owned(),
            _ => return text.trim().to_owned(),
        });
    }
    fields.truncate(6);
    fields.join(" ")
}

fn parse_fen(text: &str) -> Result<(Board, u32, u32), ConvertError> {
    let normalized = normalize_fen(text);
    let board = Board::from_str(&normalized)
        .map_err(|error| chess_error(format!("invalid FEN: {error}")))?;
    let fields: Vec<&str> = normalized.split_whitespace().collect();
    let halfmove = fields
        .get(4)
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    let fullmove = fields
        .get(5)
        .and_then(|value| value.parse().ok())
        .unwrap_or(1);
    Ok((board, halfmove, fullmove))
}

fn strip_comments(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut depth = 0usize;
    let mut in_comment = false;
    let mut chars = text.chars().peekable();
    while let Some(character) = chars.next() {
        if in_comment {
            if character == '}' {
                in_comment = false;
            }
            continue;
        }
        if depth > 0 {
            match character {
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => {}
            }
            continue;
        }
        match character {
            '{' => in_comment = true,
            '(' => depth += 1,
            ';' => {
                while let Some(next) = chars.peek() {
                    if *next == '\n' {
                        break;
                    }
                    chars.next();
                }
            }
            '$' => {
                while let Some(next) = chars.peek() {
                    if !next.is_ascii_digit() {
                        break;
                    }
                    chars.next();
                }
            }
            _ => output.push(character),
        }
    }
    output
}

fn parse_pgn(text: &str) -> Result<ParsedGame, ConvertError> {
    let text = text.trim_start_matches('\u{feff}');
    let mut headers = Vec::new();
    let mut movetext = String::new();
    let mut in_moves = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if !in_moves && trimmed.starts_with('[') && trimmed.ends_with(']') {
            let inner = &trimmed[1..trimmed.len() - 1];
            if let Some((key, value)) = inner.split_once(' ') {
                let value = value.trim().trim_matches('"').to_owned();
                headers.push((key.trim().to_owned(), value));
                continue;
            }
        }
        if !trimmed.is_empty() {
            in_moves = true;
            movetext.push_str(trimmed);
            movetext.push(' ');
        }
    }
    let fen_header = headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("FEN"))
        .map(|(_, value)| value.clone());
    let (mut board, mut halfmove, mut fullmove) = match fen_header {
        Some(fen) => parse_fen(&fen)?,
        None => (Board::default(), 0, 1),
    };
    let mut result = headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("Result"))
        .map(|(_, value)| value.clone())
        .unwrap_or_else(|| "*".to_owned());
    let cleaned = strip_comments(&movetext);
    let mut moves = Vec::new();
    for raw_token in cleaned.split_whitespace() {
        let mut token = raw_token.trim_end_matches(['!', '?']).to_owned();
        if token.is_empty() {
            continue;
        }
        if matches!(token.as_str(), "1-0" | "0-1" | "1/2-1/2" | "*") {
            result = token;
            break;
        }
        if token.starts_with(|character: char| character.is_ascii_digit()) {
            if let Some(index) = token.rfind('.') {
                token = token[index + 1..].to_owned();
                if token.is_empty() {
                    continue;
                }
            }
        }
        if token.is_empty() {
            continue;
        }
        token = token.replace("0-0-0", "O-O-O").replace("0-0", "O-O");
        let chess_move = ChessMove::from_san(&board, &token)
            .or_else(|_| {
                let trimmed = token.trim_end_matches(['+', '#']);
                ChessMove::from_san(&board, trimmed)
            })
            .map_err(|error| chess_error(format!("invalid PGN move {token:?}: {error}")))?;
        let piece = board.piece_on(chess_move.get_source());
        let capture = board.color_on(chess_move.get_dest()).is_some()
            || (piece == Some(Piece::Pawn) && board.en_passant() == Some(chess_move.get_dest()));
        if piece == Some(Piece::Pawn) || capture {
            halfmove = 0;
        } else {
            halfmove += 1;
        }
        if board.side_to_move() == Color::Black {
            fullmove += 1;
        }
        let san = move_to_san(&board, chess_move);
        board = board.make_move_new(chess_move);
        moves.push(san);
    }
    Ok(ParsedGame {
        headers,
        moves,
        board,
        halfmove,
        fullmove,
        result,
    })
}

fn fen_with_counters(board: &Board, halfmove: u32, fullmove: u32) -> String {
    let text = board.to_string();
    let mut fields: Vec<String> = text.split_whitespace().map(str::to_owned).collect();
    if fields.len() >= 6 {
        fields[4] = halfmove.to_string();
        fields[5] = fullmove.to_string();
    }
    fields.join(" ")
}

fn move_to_san(board: &Board, chess_move: ChessMove) -> String {
    let source = chess_move.get_source();
    let dest = chess_move.get_dest();
    let piece = board.piece_on(source).unwrap_or(Piece::Pawn);
    let color = board.color_on(source).unwrap_or(Color::White);
    let is_castle = piece == Piece::King
        && source.get_file() == File::E
        && matches!(dest.get_file(), File::G | File::C);
    let mut san = if is_castle {
        if dest.get_file() == File::G {
            "O-O".to_owned()
        } else {
            "O-O-O".to_owned()
        }
    } else {
        let mut text = String::new();
        if piece != Piece::Pawn {
            text.push(match piece {
                Piece::Knight => 'N',
                Piece::Bishop => 'B',
                Piece::Rook => 'R',
                Piece::Queen => 'Q',
                Piece::King => 'K',
                Piece::Pawn => 'P',
            });
            let mut alternatives = Vec::new();
            for candidate in MoveGen::new_legal(board) {
                if candidate == chess_move {
                    continue;
                }
                if candidate.get_dest() == dest
                    && board.piece_on(candidate.get_source()) == Some(piece)
                    && board.color_on(candidate.get_source()) == Some(color)
                {
                    alternatives.push(candidate.get_source());
                }
            }
            if !alternatives.is_empty() {
                let same_file = alternatives
                    .iter()
                    .any(|square| square.get_file() == source.get_file());
                let same_rank = alternatives
                    .iter()
                    .any(|square| square.get_rank() == source.get_rank());
                let file_char = (b'a' + source.get_file().to_index() as u8) as char;
                let rank_char = (b'1' + source.get_rank().to_index() as u8) as char;
                if !same_file {
                    text.push(file_char);
                } else if !same_rank {
                    text.push(rank_char);
                } else {
                    text.push(file_char);
                    text.push(rank_char);
                }
            }
        } else if board.color_on(dest).is_some() || board.en_passant() == Some(dest) {
            text.push((b'a' + source.get_file().to_index() as u8) as char);
        }
        let capture = board.color_on(dest).is_some()
            || (piece == Piece::Pawn && board.en_passant() == Some(dest));
        if capture {
            text.push('x');
        }
        text.push_str(&dest.to_string());
        if let Some(promotion) = chess_move.get_promotion() {
            text.push('=');
            text.push(match promotion {
                Piece::Knight => 'N',
                Piece::Bishop => 'B',
                Piece::Rook => 'R',
                Piece::Queen => 'Q',
                _ => 'Q',
            });
        }
        text
    };
    let next = board.make_move_new(chess_move);
    if next.status() == BoardStatus::Checkmate {
        san.push('#');
    } else if next.checkers() != &chess::EMPTY {
        san.push('+');
    }
    san
}

fn ascii_board(board: &Board) -> String {
    let mut output = String::from("   +------------------------+\n");
    for rank in (0..8).rev() {
        let rank_value = chess::ALL_RANKS[rank];
        output.push(' ');
        output.push_str(&(rank + 1).to_string());
        output.push_str(" |");
        for file in chess::ALL_FILES {
            let square = Square::make_square(rank_value, file);
            let piece = board
                .piece_on(square)
                .map(|piece| piece.to_string(board.color_on(square).unwrap_or(Color::White)))
                .unwrap_or_else(|| ".".to_owned());
            output.push(' ');
            output.push_str(&piece);
            output.push(' ');
        }
        output.push_str("|\n");
    }
    output.push_str("   +------------------------+\n");
    output.push_str("     a  b  c  d  e  f  g  h");
    output
}

fn pgn_output(game: &ParsedGame) -> String {
    let mut headers = game.headers.clone();
    if headers.is_empty() {
        headers = vec![
            ("Event".to_owned(), "?".to_owned()),
            ("Site".to_owned(), "?".to_owned()),
            ("Date".to_owned(), "????.??.??".to_owned()),
            ("Round".to_owned(), "?".to_owned()),
            ("White".to_owned(), "?".to_owned()),
            ("Black".to_owned(), "?".to_owned()),
            ("Result".to_owned(), game.result.clone()),
        ];
    } else if !headers
        .iter()
        .any(|(key, _)| key.eq_ignore_ascii_case("Result"))
    {
        headers.push(("Result".to_owned(), game.result.clone()));
    }
    let mut output = String::new();
    for (key, value) in &headers {
        output.push_str(&format!("[{key} \"{value}\"]\n"));
    }
    output.push('\n');
    let mut line = String::new();
    for (index, chess_move) in game.moves.iter().enumerate() {
        let token = if index % 2 == 0 {
            format!("{}. {} ", index / 2 + 1, chess_move)
        } else {
            format!("{chess_move} ")
        };
        if line.len() + token.len() > 80 {
            output.push_str(line.trim_end());
            output.push('\n');
            line.clear();
        }
        line.push_str(&token);
    }
    line.push_str(&game.result);
    output.push_str(line.trim_end());
    output.push('\n');
    output
}

pub(crate) fn try_convert(
    input_name: &str,
    input: &[u8],
    extension: &str,
    target: OutputFormat,
) -> Result<Option<Vec<ConvertedFile>>, ConvertError> {
    if !matches!(extension, "pgn" | "fen") {
        return Ok(None);
    }
    if !matches!(
        target,
        OutputFormat::Pgn | OutputFormat::Fen | OutputFormat::Text
    ) {
        return Ok(None);
    }
    let text = String::from_utf8_lossy(input);
    let game = if extension == "fen" {
        let (board, halfmove, fullmove) = parse_fen(&text)?;
        let normalized = fen_with_counters(&board, halfmove, fullmove);
        ParsedGame {
            headers: vec![
                ("SetUp".to_owned(), "1".to_owned()),
                ("FEN".to_owned(), normalized),
                ("Result".to_owned(), "*".to_owned()),
            ],
            moves: Vec::new(),
            board,
            halfmove,
            fullmove,
            result: "*".to_owned(),
        }
    } else {
        parse_pgn(&text)?
    };
    let bytes = match target {
        OutputFormat::Fen => {
            fen_with_counters(&game.board, game.halfmove, game.fullmove).into_bytes()
        }
        OutputFormat::Pgn => pgn_output(&game).into_bytes(),
        OutputFormat::Text => ascii_board(&game.board).into_bytes(),
        _ => return Ok(None),
    };
    Ok(Some(vec![ConvertedFile {
        name: output_name(input_name, target.extension()),
        bytes,
    }]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_fen_to_pgn_and_text() {
        let fen = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
        let pgn = try_convert("start.fen", fen.as_bytes(), "fen", OutputFormat::Pgn)
            .unwrap()
            .unwrap();
        let text = String::from_utf8(pgn[0].bytes.clone()).unwrap();
        assert!(
            text.contains("[FEN \"rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1\"]"),
            "{text}"
        );
        let ascii = try_convert("start.fen", fen.as_bytes(), "fen", OutputFormat::Text)
            .unwrap()
            .unwrap();
        let ascii = String::from_utf8(ascii[0].bytes.clone()).unwrap();
        assert!(ascii.contains(" 8 | r  n  b  q  k  b  n  r |"), "{ascii}");
    }

    #[test]
    fn converts_pgn_to_fen() {
        let pgn = "[Event \"Test\"]\n\n1. e4 e5 2. Nf3 Nc6 3. Bb5 a6 1-0\n";
        let fen = try_convert("game.pgn", pgn.as_bytes(), "pgn", OutputFormat::Fen)
            .unwrap()
            .unwrap();
        let fen = String::from_utf8(fen[0].bytes.clone()).unwrap();
        assert!(
            fen.starts_with("r1bqkbnr/1ppp1ppp/p1n5/1B2p3/4P3/5N2/PPPP1PPP/RNBQK2R w KQkq - 0 4"),
            "{fen}"
        );
    }

    #[test]
    fn round_trips_pgn() {
        let pgn = "[Event \"Test\"]\n[Result \"*\"]\n\n1. e4 e5 2. Nf3 Nc6 *\n";
        let out = try_convert("game.pgn", pgn.as_bytes(), "pgn", OutputFormat::Pgn)
            .unwrap()
            .unwrap();
        let text = String::from_utf8(out[0].bytes.clone()).unwrap();
        assert!(text.contains("1. e4 e5 2. Nf3 Nc6 *"), "{text}");
    }
}
