use super::ExprError;
use super::ast::{BinaryOp, Expr, UnaryOp};

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Number(f32),
    Ident(String),
    Plus,
    Minus,
    Star,
    Slash,
    Caret,
    LParen,
    RParen,
    Comma,
}

#[derive(Debug, Clone)]
struct SpannedToken {
    token: Token,
    pos: usize,
}

pub fn parse_expr(input: &str) -> Result<Expr, ExprError> {
    let tokens = tokenize(input)?;
    if tokens.is_empty() {
        return Err(ExprError::EmptyExpression);
    }
    let mut parser = Parser { tokens, cursor: 0 };
    let expr = parser.parse_additive()?;
    if let Some(extra) = parser.peek() {
        return Err(ExprError::Parse {
            pos: extra.pos,
            message: format!("unexpected trailing token {:?}", extra.token),
        });
    }
    Ok(expr)
}

fn tokenize(input: &str) -> Result<Vec<SpannedToken>, ExprError> {
    let bytes = input.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();

    while i < bytes.len() {
        let ch = bytes[i] as char;
        if ch.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let start = i;
        match ch {
            '+' => {
                out.push(SpannedToken {
                    token: Token::Plus,
                    pos: start,
                });
                i += 1;
            }
            '-' => {
                out.push(SpannedToken {
                    token: Token::Minus,
                    pos: start,
                });
                i += 1;
            }
            '*' => {
                out.push(SpannedToken {
                    token: Token::Star,
                    pos: start,
                });
                i += 1;
            }
            '/' => {
                out.push(SpannedToken {
                    token: Token::Slash,
                    pos: start,
                });
                i += 1;
            }
            '^' => {
                out.push(SpannedToken {
                    token: Token::Caret,
                    pos: start,
                });
                i += 1;
            }
            '(' => {
                out.push(SpannedToken {
                    token: Token::LParen,
                    pos: start,
                });
                i += 1;
            }
            ')' => {
                out.push(SpannedToken {
                    token: Token::RParen,
                    pos: start,
                });
                i += 1;
            }
            ',' => {
                out.push(SpannedToken {
                    token: Token::Comma,
                    pos: start,
                });
                i += 1;
            }
            c if c.is_ascii_digit() || c == '.' => {
                let mut seen_dot = c == '.';
                let mut seen_exp = false;
                i += 1;
                while i < bytes.len() {
                    let c2 = bytes[i] as char;
                    if c2.is_ascii_digit() {
                        i += 1;
                    } else if c2 == '.' && !seen_dot && !seen_exp {
                        seen_dot = true;
                        i += 1;
                    } else if (c2 == 'e' || c2 == 'E') && !seen_exp {
                        seen_exp = true;
                        i += 1;
                        if i < bytes.len() && matches!(bytes[i] as char, '+' | '-') {
                            i += 1;
                        }
                    } else {
                        break;
                    }
                }
                let slice = &input[start..i];
                let num = slice.parse::<f32>().map_err(|_| ExprError::Parse {
                    pos: start,
                    message: format!("invalid number literal '{slice}'"),
                })?;
                out.push(SpannedToken {
                    token: Token::Number(num),
                    pos: start,
                });
            }
            c if c.is_ascii_alphabetic() || c == '_' => {
                i += 1;
                while i < bytes.len() {
                    let c2 = bytes[i] as char;
                    if c2.is_ascii_alphanumeric() || c2 == '_' || c2 == '.' {
                        i += 1;
                    } else {
                        break;
                    }
                }
                out.push(SpannedToken {
                    token: Token::Ident(input[start..i].to_string()),
                    pos: start,
                });
            }
            other => {
                return Err(ExprError::Parse {
                    pos: start,
                    message: format!("unexpected character '{other}'"),
                });
            }
        }
    }

    Ok(out)
}

struct Parser {
    tokens: Vec<SpannedToken>,
    cursor: usize,
}

impl Parser {
    fn peek(&self) -> Option<&SpannedToken> {
        self.tokens.get(self.cursor)
    }

    fn bump(&mut self) -> Option<SpannedToken> {
        if self.cursor < self.tokens.len() {
            let tok = self.tokens[self.cursor].clone();
            self.cursor += 1;
            Some(tok)
        } else {
            None
        }
    }

    fn parse_additive(&mut self) -> Result<Expr, ExprError> {
        let mut lhs = self.parse_multiplicative()?;
        while let Some(tok) = self.peek() {
            let op = match tok.token {
                Token::Plus => BinaryOp::Add,
                Token::Minus => BinaryOp::Sub,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_multiplicative()?;
            lhs = Expr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_multiplicative(&mut self) -> Result<Expr, ExprError> {
        let mut lhs = self.parse_power()?;
        while let Some(tok) = self.peek() {
            let op = match tok.token {
                Token::Star => BinaryOp::Mul,
                Token::Slash => BinaryOp::Div,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_power()?;
            lhs = Expr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_power(&mut self) -> Result<Expr, ExprError> {
        let lhs = self.parse_unary()?;
        if let Some(tok) = self.peek()
            && tok.token == Token::Caret
        {
            self.bump();
            let rhs = self.parse_power()?;
            return Ok(Expr::Binary {
                op: BinaryOp::Pow,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            });
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<Expr, ExprError> {
        if let Some(tok) = self.peek() {
            match tok.token {
                Token::Minus => {
                    self.bump();
                    let inner = self.parse_unary()?;
                    return Ok(Expr::Unary {
                        op: UnaryOp::Neg,
                        expr: Box::new(inner),
                    });
                }
                Token::Plus => {
                    self.bump();
                    let inner = self.parse_unary()?;
                    return Ok(Expr::Unary {
                        op: UnaryOp::Pos,
                        expr: Box::new(inner),
                    });
                }
                _ => {}
            }
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> Result<Expr, ExprError> {
        let Some(tok) = self.bump() else {
            return Err(ExprError::Parse {
                pos: 0,
                message: "unexpected end of expression".to_string(),
            });
        };

        match tok.token {
            Token::Number(n) => Ok(Expr::Number(n)),
            Token::Ident(name) => {
                if self.peek().is_some_and(|t| t.token == Token::LParen) {
                    self.bump();
                    let mut args = Vec::new();
                    if !self.peek().is_some_and(|t| t.token == Token::RParen) {
                        loop {
                            args.push(self.parse_additive()?);
                            if self.peek().is_some_and(|t| t.token == Token::Comma) {
                                self.bump();
                            } else {
                                break;
                            }
                        }
                    }
                    match self.bump() {
                        Some(SpannedToken {
                            token: Token::RParen,
                            ..
                        }) => Ok(Expr::Call { name, args }),
                        Some(other) => Err(ExprError::Parse {
                            pos: other.pos,
                            message: format!("expected ')', found {:?}", other.token),
                        }),
                        None => Err(ExprError::Parse {
                            pos: tok.pos,
                            message: format!("unclosed function call '{name}('"),
                        }),
                    }
                } else {
                    Ok(Expr::Var(name))
                }
            }
            Token::LParen => {
                let inner = self.parse_additive()?;
                match self.bump() {
                    Some(SpannedToken {
                        token: Token::RParen,
                        ..
                    }) => Ok(inner),
                    Some(other) => Err(ExprError::Parse {
                        pos: other.pos,
                        message: format!("expected ')', found {:?}", other.token),
                    }),
                    None => Err(ExprError::Parse {
                        pos: tok.pos,
                        message: "unclosed '('".to_string(),
                    }),
                }
            }
            other => Err(ExprError::Parse {
                pos: tok.pos,
                message: format!("unexpected token {other:?}"),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_meteorological_expressions() {
        let e1 = parse_expr("t2m - 273.15").expect("celsius expr");
        assert_eq!(e1.to_string(), "(t2m - 273.15)");

        let e2 = parse_expr("hypot(u10, v10) * 1.94384").expect("wind knots");
        assert_eq!(e2.to_string(), "(hypot(u10, v10) * 1.94384)");

        let e3 = parse_expr("clip(diff(tp), 0, 50)").expect("clip diff");
        assert_eq!(e3.to_string(), "clip(diff(tp), 0, 50)");
    }
}
