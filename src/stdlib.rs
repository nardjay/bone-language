use crate::ast::*;
use crate::checker::{future_type, std_handle_type, Checker, Resolved};
use crate::diag::{BResult, Diagnostic};

/// Built-in method names per receiver type, for did-you-mean
/// suggestions on unknown-method errors. Keep in step with the
/// match in `builtin_method` below and the Bone checker's table.
pub(crate) fn builtin_method_names(rt: &Type) -> &'static [&'static str] {
    match rt {
        Type::StringT => &[
            "len", "char_count", "upper", "lower", "trim", "contains", "starts_with",
            "ends_with", "replace", "split", "repeat", "index_of", "slice", "chars",
            "to_int", "to_float", "as_ptr",
        ],
        Type::VecT(_) | Type::Slice(_) => &[
            "len", "is_empty", "push", "reserve", "capacity", "pop", "first", "last",
            "get", "set", "insert", "remove", "contains", "index_of", "reverse",
            "sort", "clear", "slice", "concat", "join", "sum", "min", "max", "map",
            "filter", "find", "any", "all", "fold", "enumerate",
        ],
        Type::Array(_, _) => &["len", "is_empty"],
        Type::MapT(_, _) => &[
            "len", "is_empty", "get", "get_or", "has", "set", "insert", "remove",
            "keys", "values", "clear",
        ],
        Type::OptionT(_) => &["is_some", "is_none", "unwrap", "unwrap_or", "map"],
        Type::ResultT(_, _) => &["is_ok", "is_err", "unwrap", "unwrap_or", "map"],
        Type::Json => &[
            "kind", "is_null", "is_bool", "is_int", "is_float", "is_string",
            "is_array", "is_object", "as_int", "as_float", "as_bool", "as_string",
            "get", "at", "len", "stringify",
        ],
        _ => &[],
    }
}

impl Checker {
    fn arg_tys(&mut self, args: &[Arg], expected: &[Type], span: &crate::diag::Span, fname: &str) -> BResult<Vec<Type>> {
        if args.len() != expected.len() {
            return Err(Diagnostic::new(span.clone(), "E3201",
                format!("{} takes {} argument(s), found {}", fname, expected.len(), args.len())));
        }
        let mut out = Vec::new();
        for (a, exp) in args.iter().zip(expected.iter()) {
            let t = self.expr(&a.value, Some(exp))?;
            self.unify(exp, &t, &a.value.span, &format!("in argument of {}", fname))?;
            out.push(self.resolve(exp));
        }
        Ok(out)
    }
    fn any_arg(&mut self, args: &[Arg], n: usize, span: &crate::diag::Span, fname: &str) -> BResult<Vec<Type>> {
        if args.len() != n {
            return Err(Diagnostic::new(span.clone(), "E3201",
                format!("{} takes {} argument(s), found {}", fname, n, args.len())));
        }
        let mut out = Vec::new();
        for a in args {
            out.push(self.expr(&a.value, None)?);
        }
        Ok(out)
    }

    pub(crate) fn builtin_call(
        &mut self,
        e: &Expr,
        name: &str,
        args: &[Arg],
        _expected: Option<&Type>,
    ) -> BResult<Option<Type>> {
        let span = &e.span;
        let ty = match name {
            "println" | "print" | "eprintln" => {
                if args.len() > 1 {
                    return Err(Diagnostic::new(span.clone(), "E3201",
                        format!("{} takes 0 or 1 argument", name)));
                }
                if args.len() == 1 {
                    self.expr(&args[0].value, None)?;
                }
                Type::Unit
            }
            "panic" => {
                self.arg_tys(args, &[Type::StringT], span, name)?;
                Type::Never
            }
            "assert" => {
                if args.len() == 1 {
                    self.arg_tys(args, &[Type::Bool], span, name)?;
                } else {
                    self.arg_tys(args, &[Type::Bool, Type::StringT], span, name)?;
                }
                Type::Unit
            }
            "assert_eq" => {
                let tys = self.any_arg(args, 2, span, name)?;
                self.unify(&tys[0], &tys[1], span, "in assert_eq")?;
                Type::Unit
            }
            "read_line" | "input" => {
                if args.len() == 1 {
                    self.arg_tys(args, &[Type::StringT], span, name)?;
                } else if !args.is_empty() {
                    return Err(Diagnostic::new(span.clone(), "E3201", "read_line takes 0 or 1 argument"));
                }
                Type::StringT
            }
            "to_float" => {
                let tys = self.any_arg(args, 1, span, name)?;
                if !tys[0].is_numeric() {
                    return Err(Diagnostic::new(span.clone(), "E3202",
                        format!("to_float needs a number, found {}", tys[0].display())));
                }
                Type::Float
            }
            "to_int" => {
                let tys = self.any_arg(args, 1, span, name)?;
                if !tys[0].is_numeric() && tys[0] != Type::Char && tys[0] != Type::Bool {
                    return Err(Diagnostic::new(span.clone(), "E3202",
                        format!("to_int needs a number, Char, or Bool, found {}", tys[0].display())));
                }
                Type::Int
            }
            "to_string" => {
                self.any_arg(args, 1, span, name)?;
                Type::StringT
            }
            "parse_int" => {
                self.arg_tys(args, &[Type::StringT], span, name)?;
                Type::ResultT(Box::new(Type::Int), Box::new(Type::StringT))
            }
            "parse_float" => {
                self.arg_tys(args, &[Type::StringT], span, name)?;
                Type::ResultT(Box::new(Type::Float), Box::new(Type::StringT))
            }
            "len" => {
                let tys = self.any_arg(args, 1, span, name)?;
                match &tys[0] {
                    Type::StringT | Type::VecT(_) | Type::MapT(_, _) | Type::Array(_, _)
                    | Type::Slice(_) => Type::Int,
                    other => {
                        return Err(Diagnostic::new(span.clone(), "E3202",
                            format!("len needs String, Vec, Map, or array, found {}", other.display())));
                    }
                }
            }
            "sqrt" | "sin" | "cos" | "tan" | "exp" | "log" | "floor" | "ceil" | "round" => {
                self.arg_tys(args, &[Type::Float], span, name)?;
                Type::Float
            }
            "pow" => {
                self.arg_tys(args, &[Type::Float, Type::Float], span, name)?;
                Type::Float
            }
            "abs" | "min" | "max" | "clamp" => {
                let n = if name == "abs" { 1 } else if name == "clamp" { 3 } else { 2 };
                let tys = self.any_arg(args, n, span, name)?;
                for t in &tys[1..] {
                    self.unify(&tys[0], t, span, &format!("in {}", name))?;
                }
                if !tys[0].is_numeric() {
                    return Err(Diagnostic::new(span.clone(), "E3202",
                        format!("{} needs numbers, found {}", name, tys[0].display())));
                }
                tys[0].clone()
            }
            "ptr_of" | "ptr_mut_of" => {
                self.require_unsafe(span, name)?;
                if args.len() != 1 {
                    return Err(Diagnostic::new(span.clone(), "E3201", format!("{} takes 1 argument", name)));
                }
                let t = self.expr(&args[0].value, None)?;
                Type::Ptr(Box::new(t), name == "ptr_mut_of")
            }
            "exit" => {
                self.arg_tys(args, &[Type::Int], span, name)?;
                Type::Never
            }
            "range" => {
                // list.range(n) style also exists; global range(a,b) -> Vec<Int>
                if args.len() == 1 {
                    self.arg_tys(args, &[Type::Int], span, name)?;
                } else {
                    self.arg_tys(args, &[Type::Int, Type::Int], span, name)?;
                }
                Type::VecT(Box::new(Type::Int))
            }
            _ => return Ok(None),
        };
        self.ann.calls.insert(e.id, Resolved::Builtin(name.to_string()));
        Ok(Some(ty))
    }

    pub(crate) fn std_call(
        &mut self,
        e: &Expr,
        canon: &str,
        args: &[Arg],
        expected: Option<&Type>,
    ) -> BResult<Type> {
        let span = &e.span;
        let ty = match canon {
            // math
            "math.abs" | "math.min" | "math.max" | "math.clamp" => {
                let short = canon.trim_start_matches("math.");
                let n = if short == "abs" { 1 } else if short == "clamp" { 3 } else { 2 };
                let tys = self.any_arg(args, n, span, canon)?;
                for t in &tys[1..] {
                    self.unify(&tys[0], t, span, &format!("in {}", canon))?;
                }
                if !tys[0].is_numeric() {
                    return Err(Diagnostic::new(span.clone(), "E3202",
                        format!("{} needs numbers, found {}", canon, tys[0].display())));
                }
                tys[0].clone()
            }
            "math.sqrt" | "math.sin" | "math.cos" | "math.tan" | "math.exp" | "math.log"
            | "math.floor" | "math.ceil" | "math.round" => {
                self.arg_tys(args, &[Type::Float], span, canon)?;
                Type::Float
            }
            "math.pow" => {
                self.arg_tys(args, &[Type::Float, Type::Float], span, canon)?;
                Type::Float
            }
            "math.pi" | "math.e" => {
                self.arg_tys(args, &[], span, canon)?;
                Type::Float
            }
            // string
            "string.split" => {
                self.arg_tys(args, &[Type::StringT, Type::StringT], span, canon)?;
                Type::VecT(Box::new(Type::StringT))
            }
            "string.join" => {
                self.arg_tys(args, &[Type::VecT(Box::new(Type::StringT)), Type::StringT], span, canon)?;
                Type::StringT
            }
            "string.trim" | "string.upper" | "string.lower" => {
                self.arg_tys(args, &[Type::StringT], span, canon)?;
                Type::StringT
            }
            "string.contains" | "string.starts_with" | "string.ends_with" => {
                self.arg_tys(args, &[Type::StringT, Type::StringT], span, canon)?;
                Type::Bool
            }
            "string.replace" => {
                self.arg_tys(args, &[Type::StringT, Type::StringT, Type::StringT], span, canon)?;
                Type::StringT
            }
            "string.repeat" => {
                self.arg_tys(args, &[Type::StringT, Type::Int], span, canon)?;
                Type::StringT
            }
            "string.len" | "string.index_of" => {
                if canon == "string.len" {
                    self.arg_tys(args, &[Type::StringT], span, canon)?;
                } else {
                    self.arg_tys(args, &[Type::StringT, Type::StringT], span, canon)?;
                }
                Type::Int
            }
            "string.parse_int" => {
                self.arg_tys(args, &[Type::StringT], span, canon)?;
                Type::ResultT(Box::new(Type::Int), Box::new(Type::StringT))
            }
            "string.parse_float" => {
                self.arg_tys(args, &[Type::StringT], span, canon)?;
                Type::ResultT(Box::new(Type::Float), Box::new(Type::StringT))
            }
            // list (free functions; methods also exist)
            "list.map" | "list.filter" | "list.fold" | "list.find" | "list.any" | "list.all" => {
                if args.len() != if canon == "list.fold" { 3 } else { 2 } {
                    return Err(Diagnostic::new(span.clone(), "E3201",
                        format!("{} takes {} arguments", canon, if canon == "list.fold" { 3 } else { 2 })));
                }
                let lt = self.expr(&args[0].value, None)?;
                let elem = match self.resolve(&lt) {
                    Type::VecT(e) => *e,
                    other => {
                        return Err(Diagnostic::new(span.clone(), "E3202",
                            format!("{} needs a Vec first, found {}", canon, other.display())));
                    }
                };
                // delegate to method typing by constructing expected closure type
                match canon {
                    "list.map" => {
                        let out = self.fresh();
                        let ft = Type::FnT(vec![elem], Box::new(out.clone()));
                        let at = self.expr(&args[1].value, Some(&ft))?;
                        self.unify(&ft, &at, span, "in list.map function")?;
                        Type::VecT(Box::new(self.resolve(&out)))
                    }
                    "list.filter" | "list.any" | "list.all" => {
                        let ft = Type::FnT(vec![elem], Box::new(Type::Bool));
                        let at = self.expr(&args[1].value, Some(&ft))?;
                        self.unify(&ft, &at, span, "in filter function")?;
                        if canon == "list.filter" {
                            Type::VecT(Box::new(self.resolve(&elem_type_of(&lt))))
                        } else {
                            Type::Bool
                        }
                    }
                    "list.find" => {
                        let ft = Type::FnT(vec![elem.clone()], Box::new(Type::Bool));
                        let at = self.expr(&args[1].value, Some(&ft))?;
                        self.unify(&ft, &at, span, "in find function")?;
                        Type::OptionT(Box::new(elem))
                    }
                    _ => {
                        // fold(list, init, fn)
                        let init_t = self.expr(&args[1].value, None)?;
                        let ft = Type::FnT(vec![init_t.clone(), elem], Box::new(init_t.clone()));
                        let at = self.expr(&args[2].value, Some(&ft))?;
                        self.unify(&ft, &at, span, "in fold function")?;
                        init_t
                    }
                }
            }
            "list.with_capacity" => {
                self.arg_tys(args, &[Type::Int], span, canon)?;
                match expected {
                    Some(t @ Type::VecT(_)) => t.clone(),
                    _ => Type::VecT(Box::new(self.fresh())),
                }
            }
            "list.sort" | "list.reverse" => {
                let tys = self.any_arg(args, 1, span, canon)?;
                match &tys[0] {
                    Type::VecT(_) => tys[0].clone(),
                    other => {
                        return Err(Diagnostic::new(span.clone(), "E3202",
                            format!("{} needs a Vec, found {}", canon, other.display())));
                    }
                }
            }
            "list.sum" | "list.min" | "list.max" => {
                let tys = self.any_arg(args, 1, span, canon)?;
                match &tys[0] {
                    Type::VecT(elem) => {
                        if canon == "list.sum" {
                            (**elem).clone()
                        } else {
                            Type::OptionT(elem.clone())
                        }
                    }
                    other => {
                        return Err(Diagnostic::new(span.clone(), "E3202",
                            format!("{} needs a Vec, found {}", canon, other.display())));
                    }
                }
            }
            "list.range" => {
                if args.len() == 1 {
                    self.arg_tys(args, &[Type::Int], span, canon)?;
                } else {
                    self.arg_tys(args, &[Type::Int, Type::Int], span, canon)?;
                }
                Type::VecT(Box::new(Type::Int))
            }
            // map
            "map.keys" | "map.values" | "map.get" | "map.has" | "map.len" | "map.remove" | "map.set" | "map.insert" => {
                if args.is_empty() {
                    return Err(Diagnostic::new(span.clone(), "E3201", format!("{} needs a Map first", canon)));
                }
                let mt = self.expr(&args[0].value, None)?;
                let (k, v) = match self.resolve(&mt) {
                    Type::MapT(k, v) => (*k, *v),
                    other => {
                        return Err(Diagnostic::new(span.clone(), "E3202",
                            format!("{} needs a Map first, found {}", canon, other.display())));
                    }
                };
                match canon {
                    "map.keys" => Type::VecT(Box::new(k)),
                    "map.values" => Type::VecT(Box::new(v)),
                    "map.len" => Type::Int,
                    "map.get" => {
                        self.arg_tys(&args[1..], &[k], span, canon)?;
                        Type::OptionT(Box::new(v))
                    }
                    "map.has" | "map.remove" => {
                        self.arg_tys(&args[1..], &[k], span, canon)?;
                        Type::Bool
                    }
                    _ => {
                        self.arg_tys(&args[1..], &[k, v], span, canon)?;
                        Type::Unit
                    }
                }
            }
            "map.new" => {
                self.arg_tys(args, &[], span, canon)?;
                match expected {
                    Some(t @ Type::MapT(_, _)) => t.clone(),
                    _ => Type::MapT(Box::new(Type::StringT), Box::new(self.fresh())),
                }
            }
            // file
            "file.read" => {
                self.arg_tys(args, &[Type::StringT], span, canon)?;
                Type::ResultT(Box::new(Type::StringT), Box::new(Type::StringT))
            }
            "file.write" | "file.append" => {
                self.arg_tys(args, &[Type::StringT, Type::StringT], span, canon)?;
                Type::ResultT(Box::new(Type::Unit), Box::new(Type::StringT))
            }
            "file.exists" => {
                self.arg_tys(args, &[Type::StringT], span, canon)?;
                Type::Bool
            }
            "file.delete" => {
                self.arg_tys(args, &[Type::StringT], span, canon)?;
                Type::ResultT(Box::new(Type::Unit), Box::new(Type::StringT))
            }
            // json
            "json.parse" => {
                self.arg_tys(args, &[Type::StringT], span, canon)?;
                Type::ResultT(Box::new(Type::Json), Box::new(Type::StringT))
            }
            "json.stringify" => {
                self.arg_tys(args, &[Type::Json], span, canon)?;
                Type::StringT
            }
            "json.null" => {
                self.arg_tys(args, &[], span, canon)?;
                Type::Json
            }
            "json.bool" => {
                self.arg_tys(args, &[Type::Bool], span, canon)?;
                Type::Json
            }
            "json.int" => {
                self.arg_tys(args, &[Type::Int], span, canon)?;
                Type::Json
            }
            "json.float" => {
                self.arg_tys(args, &[Type::Float], span, canon)?;
                Type::Json
            }
            "json.string" => {
                self.arg_tys(args, &[Type::StringT], span, canon)?;
                Type::Json
            }
            "json.array" => {
                self.arg_tys(args, &[Type::VecT(Box::new(Type::Json))], span, canon)?;
                Type::Json
            }
            "json.object" => {
                self.arg_tys(args, &[Type::MapT(Box::new(Type::StringT), Box::new(Type::Json))], span, canon)?;
                Type::Json
            }
            // time
            "time.now_ms" => {
                self.arg_tys(args, &[], span, canon)?;
                Type::Int
            }
            "time.sleep_ms" => {
                self.arg_tys(args, &[Type::Int], span, canon)?;
                Type::Unit
            }
            "time.format" => {
                self.arg_tys(args, &[Type::Int], span, canon)?;
                Type::StringT
            }
            "time.now_string" => {
                self.arg_tys(args, &[], span, canon)?;
                Type::StringT
            }
            // random
            "random.seed" => {
                self.arg_tys(args, &[Type::Int], span, canon)?;
                Type::Unit
            }
            "random.next" => {
                self.arg_tys(args, &[], span, canon)?;
                Type::Int
            }
            "random.range" => {
                self.arg_tys(args, &[Type::Int, Type::Int], span, canon)?;
                Type::Int
            }
            "random.float" => {
                self.arg_tys(args, &[], span, canon)?;
                Type::Float
            }
            "random.choice" => {
                let tys = self.any_arg(args, 1, span, canon)?;
                match &tys[0] {
                    Type::VecT(elem) => Type::OptionT(elem.clone()),
                    other => {
                        return Err(Diagnostic::new(span.clone(), "E3202",
                            format!("random.choice needs a Vec, found {}", other.display())));
                    }
                }
            }
            "random.shuffle" => {
                let tys = self.any_arg(args, 1, span, canon)?;
                match &tys[0] {
                    Type::VecT(_) => tys[0].clone(),
                    other => {
                        return Err(Diagnostic::new(span.clone(), "E3202",
                            format!("random.shuffle needs a Vec, found {}", other.display())));
                    }
                }
            }
            // test
            "test.assert" => {
                if args.len() == 1 {
                    self.arg_tys(args, &[Type::Bool], span, canon)?;
                } else {
                    self.arg_tys(args, &[Type::Bool, Type::StringT], span, canon)?;
                }
                Type::Unit
            }
            "test.assert_eq" => {
                let tys = self.any_arg(args, 2, span, canon)?;
                self.unify(&tys[0], &tys[1], span, "in assert_eq")?;
                Type::Unit
            }
            // net (std.net): every fallible call is Result<_, String>;
            // network failure is an Err value, never a panic.
            "net.tcp_connect" => {
                self.arg_tys(args, &[Type::StringT, Type::Int], span, canon)?;
                Type::ResultT(
                    Box::new(std_handle_type("TcpStream")),
                    Box::new(Type::StringT),
                )
            }
            "net.tcp_listen" => {
                self.arg_tys(args, &[Type::Int], span, canon)?;
                Type::ResultT(
                    Box::new(std_handle_type("TcpListener")),
                    Box::new(Type::StringT),
                )
            }
            "net.listener_port" => {
                self.arg_tys(args, &[std_handle_type("TcpListener")], span, canon)?;
                Type::Int
            }
            "net.tcp_accept" => {
                self.arg_tys(args, &[std_handle_type("TcpListener")], span, canon)?;
                Type::ResultT(
                    Box::new(std_handle_type("TcpStream")),
                    Box::new(Type::StringT),
                )
            }
            "net.tcp_read" => {
                self.arg_tys(args, &[std_handle_type("TcpStream"), Type::Int], span, canon)?;
                Type::ResultT(Box::new(Type::StringT), Box::new(Type::StringT))
            }
            "net.tcp_write" => {
                self.arg_tys(
                    args,
                    &[std_handle_type("TcpStream"), Type::StringT],
                    span,
                    canon,
                )?;
                Type::ResultT(Box::new(Type::Int), Box::new(Type::StringT))
            }
            "net.tcp_close" => {
                self.arg_tys(args, &[std_handle_type("TcpStream")], span, canon)?;
                Type::Unit
            }
            "net.listener_close" => {
                self.arg_tys(args, &[std_handle_type("TcpListener")], span, canon)?;
                Type::Unit
            }
            "net.tcp_set_timeout" => {
                self.arg_tys(args, &[std_handle_type("TcpStream"), Type::Int], span, canon)?;
                Type::ResultT(Box::new(Type::Unit), Box::new(Type::StringT))
            }
            "net.udp_bind" => {
                self.arg_tys(args, &[Type::Int], span, canon)?;
                Type::ResultT(
                    Box::new(std_handle_type("UdpSocket")),
                    Box::new(Type::StringT),
                )
            }
            "net.udp_port" => {
                self.arg_tys(args, &[std_handle_type("UdpSocket")], span, canon)?;
                Type::Int
            }
            "net.udp_send" => {
                self.arg_tys(
                    args,
                    &[
                        std_handle_type("UdpSocket"),
                        Type::StringT,
                        Type::Int,
                        Type::StringT,
                    ],
                    span,
                    canon,
                )?;
                Type::ResultT(Box::new(Type::Int), Box::new(Type::StringT))
            }
            "net.udp_recv" => {
                self.arg_tys(args, &[std_handle_type("UdpSocket"), Type::Int], span, canon)?;
                Type::ResultT(Box::new(Type::StringT), Box::new(Type::StringT))
            }
            "net.udp_close" => {
                self.arg_tys(args, &[std_handle_type("UdpSocket")], span, canon)?;
                Type::Unit
            }
            "net.resolve" => {
                self.arg_tys(args, &[Type::StringT], span, canon)?;
                Type::ResultT(Box::new(Type::StringT), Box::new(Type::StringT))
            }
            "net.http_get" => {
                self.arg_tys(args, &[Type::StringT], span, canon)?;
                Type::ResultT(Box::new(Type::StringT), Box::new(Type::StringT))
            }
            "net.http_post" => {
                // http_post(url, body, content_type); the 2-argument
                // form defaults the content type in codegen/runtime.
                if args.len() == 2 {
                    self.arg_tys(args, &[Type::StringT, Type::StringT], span, canon)?;
                } else {
                    self.arg_tys(
                        args,
                        &[Type::StringT, Type::StringT, Type::StringT],
                        span,
                        canon,
                    )?;
                }
                Type::ResultT(Box::new(Type::StringT), Box::new(Type::StringT))
            }
            // thread (std.thread)
            "thread.spawn" => {
                let ft = Type::FnT(vec![], Box::new(Type::Unit));
                self.arg_tys(args, &[ft], span, canon)?;
                std_handle_type("Thread")
            }
            "thread.join" => {
                self.arg_tys(args, &[std_handle_type("Thread")], span, canon)?;
                Type::Unit
            }
            "thread.sleep_ms" => {
                self.arg_tys(args, &[Type::Int], span, canon)?;
                Type::Unit
            }
            "thread.yield" => {
                self.arg_tys(args, &[], span, canon)?;
                Type::Unit
            }
            "thread.channel" => {
                self.arg_tys(args, &[], span, canon)?;
                // Element type comes from the annotation when present,
                // otherwise it is inferred from send/recv use (a fresh
                // variable unified by those calls, like map.new).
                match expected {
                    Some(t @ Type::Named(n, a)) if n == "Channel" && a.len() == 1 => {
                        t.clone()
                    }
                    _ => Type::Named("Channel".to_string(), vec![self.fresh()]),
                }
            }
            "thread.send" => {
                let elem = self.fresh();
                let ch = Type::Named("Channel".to_string(), vec![elem.clone()]);
                self.arg_tys(args, &[ch, elem], span, canon)?;
                Type::Unit
            }
            "thread.recv" => {
                let elem = self.fresh();
                let ch = Type::Named("Channel".to_string(), vec![elem.clone()]);
                self.arg_tys(args, &[ch], span, canon)?;
                self.resolve(&elem)
            }
            "thread.try_recv" => {
                let elem = self.fresh();
                let ch = Type::Named("Channel".to_string(), vec![elem.clone()]);
                self.arg_tys(args, &[ch], span, canon)?;
                Type::OptionT(Box::new(self.resolve(&elem)))
            }
            "thread.channel_close" => {
                let elem = self.fresh();
                let ch = Type::Named("Channel".to_string(), vec![elem]);
                self.arg_tys(args, &[ch], span, canon)?;
                Type::Unit
            }
            "thread.mutex_new" => {
                self.arg_tys(args, &[], span, canon)?;
                std_handle_type("Mutex")
            }
            "thread.mutex_lock" | "thread.lock" => {
                self.arg_tys(args, &[std_handle_type("Mutex")], span, canon)?;
                Type::Unit
            }
            "thread.mutex_unlock" | "thread.unlock" => {
                self.arg_tys(args, &[std_handle_type("Mutex")], span, canon)?;
                Type::Unit
            }
            "thread.atomic_new" => {
                self.arg_tys(args, &[Type::Int], span, canon)?;
                std_handle_type("Atomic")
            }
            "thread.atomic_load" => {
                self.arg_tys(args, &[std_handle_type("Atomic")], span, canon)?;
                Type::Int
            }
            "thread.atomic_store" => {
                self.arg_tys(args, &[std_handle_type("Atomic"), Type::Int], span, canon)?;
                Type::Unit
            }
            "thread.atomic_add" => {
                self.arg_tys(args, &[std_handle_type("Atomic"), Type::Int], span, canon)?;
                Type::Int
            }
            "thread.atomic_cas" => {
                self.arg_tys(
                    args,
                    &[std_handle_type("Atomic"), Type::Int, Type::Int],
                    span,
                    canon,
                )?;
                Type::Bool
            }
            // async (std.async): thread-per-task futures. Calling an
            // async fn, async.spawn, or async.sleep_ms starts the task
            // immediately; await (inside async fn) or the blocking
            // helpers below collect the result.
            "async.spawn" => {
                // spawn(|| expr) -> Future<T>: the closure takes no
                // arguments (capture what it needs) and its return
                // value becomes the future's value.
                let out = self.fresh();
                let ft = Type::FnT(vec![], Box::new(out.clone()));
                self.arg_tys(args, &[ft], span, canon)?;
                future_type(self.resolve(&out))
            }
            "async.sleep_ms" => {
                self.arg_tys(args, &[Type::Int], span, canon)?;
                future_type(Type::Unit)
            }
            "async.block_on" => {
                let elem = self.fresh();
                self.arg_tys(args, &[future_type(elem.clone())], span, canon)?;
                self.resolve(&elem)
            }
            "async.try_await" => {
                let elem = self.fresh();
                self.arg_tys(args, &[future_type(elem.clone())], span, canon)?;
                Type::OptionT(Box::new(self.resolve(&elem)))
            }
            "async.timeout" => {
                let elem = self.fresh();
                self.arg_tys(args, &[future_type(elem.clone()), Type::Int], span, canon)?;
                Type::OptionT(Box::new(self.resolve(&elem)))
            }
            "async.join_all" => {
                let elem = self.fresh();
                self.arg_tys(
                    args,
                    &[Type::VecT(Box::new(future_type(elem.clone())))],
                    span,
                    canon,
                )?;
                Type::VecT(Box::new(self.resolve(&elem)))
            }
            "async.select" => {
                let elem = self.fresh();
                self.arg_tys(
                    args,
                    &[Type::VecT(Box::new(future_type(elem.clone())))],
                    span,
                    canon,
                )?;
                self.resolve(&elem)
            }
            // sys
            "sys.exit" => {
                self.arg_tys(args, &[Type::Int], span, canon)?;
                Type::Never
            }
            "sys.getenv" => {
                self.arg_tys(args, &[Type::StringT], span, canon)?;
                Type::OptionT(Box::new(Type::StringT))
            }
            "sys.platform" | "sys.arch" => {
                self.arg_tys(args, &[], span, canon)?;
                Type::StringT
            }
            _ => {
                return Err(Diagnostic::new(span.clone(), "E3203",
                    format!("std library has no function {}", canon))
                    .hint("see LANGUAGE.md for the full stdlib list"));
            }
        };
        self.ann.calls.insert(e.id, Resolved::Builtin(canon.to_string()));
        Ok(ty)
    }

    pub(crate) fn builtin_method(
        &mut self,
        e: &Expr,
        rt: &Type,
        recv: &Expr,
        name: &str,
        args: &[Arg],
        _expected: Option<&Type>,
    ) -> BResult<Option<Type>> {
        let span = &e.span;
        let canon = format!("method.{}", name);
        let ty = match (rt, name) {
            (Type::StringT, "len") => {
                self.arg_tys(args, &[], span, name)?;
                Type::Int
            }
            (Type::StringT, "char_count") => {
                self.arg_tys(args, &[], span, name)?;
                Type::Int
            }
            (Type::StringT, "upper" | "lower" | "trim") => {
                self.arg_tys(args, &[], span, name)?;
                Type::StringT
            }
            (Type::StringT, "contains" | "starts_with" | "ends_with") => {
                self.arg_tys(args, &[Type::StringT], span, name)?;
                Type::Bool
            }
            (Type::StringT, "replace") => {
                self.arg_tys(args, &[Type::StringT, Type::StringT], span, name)?;
                Type::StringT
            }
            (Type::StringT, "split") => {
                self.arg_tys(args, &[Type::StringT], span, name)?;
                Type::VecT(Box::new(Type::StringT))
            }
            (Type::StringT, "repeat") => {
                self.arg_tys(args, &[Type::Int], span, name)?;
                Type::StringT
            }
            (Type::StringT, "index_of") => {
                self.arg_tys(args, &[Type::StringT], span, name)?;
                Type::Int
            }
            (Type::StringT, "slice") => {
                self.arg_tys(args, &[Type::Int, Type::Int], span, name)?;
                Type::StringT
            }
            (Type::StringT, "chars") => {
                self.arg_tys(args, &[], span, name)?;
                Type::VecT(Box::new(Type::Char))
            }
            (Type::StringT, "to_int") => {
                self.arg_tys(args, &[], span, name)?;
                Type::ResultT(Box::new(Type::Int), Box::new(Type::StringT))
            }
            (Type::StringT, "to_float") => {
                self.arg_tys(args, &[], span, name)?;
                Type::ResultT(Box::new(Type::Float), Box::new(Type::StringT))
            }
            (Type::StringT, "as_ptr") => {
                self.require_unsafe(span, "string.as_ptr()")?;
                self.arg_tys(args, &[], span, name)?;
                Type::Ptr(Box::new(Type::Byte), false)
            }
            (Type::Array(_, _), "len") => {
                self.arg_tys(args, &[], span, name)?;
                Type::Int
            }
            (Type::Array(_, _), "is_empty") => {
                self.arg_tys(args, &[], span, name)?;
                Type::Bool
            }
            (Type::VecT(elem), _) => {
                let elem = (**elem).clone();
                match name {
                    "len" | "is_empty" => {
                        self.arg_tys(args, &[], span, name)?;
                        if name == "len" { Type::Int } else { Type::Bool }
                    }
                    "push" => {
                        self.check_mutable_root(recv, span)?;
                        self.arg_tys(args, &[elem], span, name)?;
                        Type::Unit
                    }
                    "reserve" => {
                        self.check_mutable_root(recv, span)?;
                        self.arg_tys(args, &[Type::Int], span, name)?;
                        Type::Unit
                    }
                    "capacity" => {
                        self.arg_tys(args, &[], span, name)?;
                        Type::Int
                    }
                    "pop" | "first" | "last" => {
                        if name == "pop" {
                            self.check_mutable_root(recv, span)?;
                        }
                        self.arg_tys(args, &[], span, name)?;
                        Type::OptionT(Box::new(elem))
                    }
                    "get" => {
                        self.arg_tys(args, &[Type::Int], span, name)?;
                        Type::OptionT(Box::new(elem))
                    }
                    "set" => {
                        self.check_mutable_root(recv, span)?;
                        self.arg_tys(args, &[Type::Int, elem], span, name)?;
                        Type::Unit
                    }
                    "insert" => {
                        self.check_mutable_root(recv, span)?;
                        self.arg_tys(args, &[Type::Int, elem], span, name)?;
                        Type::Unit
                    }
                    "remove" => {
                        self.check_mutable_root(recv, span)?;
                        self.arg_tys(args, &[Type::Int], span, name)?;
                        elem
                    }
                    "contains" => {
                        self.arg_tys(args, &[elem], span, name)?;
                        Type::Bool
                    }
                    "index_of" => {
                        self.arg_tys(args, &[elem], span, name)?;
                        Type::Int
                    }
                    "reverse" | "sort" | "clear" => {
                        self.check_mutable_root(recv, span)?;
                        self.arg_tys(args, &[], span, name)?;
                        if name == "clear" { Type::Unit } else { rt.clone() }
                    }
                    "slice" => {
                        self.arg_tys(args, &[Type::Int, Type::Int], span, name)?;
                        rt.clone()
                    }
                    "concat" => {
                        self.arg_tys(args, &[rt.clone()], span, name)?;
                        rt.clone()
                    }
                    "join" => {
                        if !matches!(elem, Type::StringT) {
                            return Err(Diagnostic::new(span.clone(), "E3112",
                                format!("join works on Vec<String>, found Vec<{}>", elem.display()))
                                .hint("convert the elements to String first, e.g. with map(|x| x.to_string())"));
                        }
                        self.arg_tys(args, &[Type::StringT], span, name)?;
                        Type::StringT
                    }
                    "sum" => {
                        self.arg_tys(args, &[], span, name)?;
                        elem
                    }
                    "min" | "max" => {
                        self.arg_tys(args, &[], span, name)?;
                        Type::OptionT(Box::new(elem))
                    }
                    "map" => {
                        let out = self.fresh();
                        let ft = Type::FnT(vec![elem], Box::new(out.clone()));
                        self.arg_tys(args, &[ft], span, name)?;
                        Type::VecT(Box::new(self.resolve(&out)))
                    }
                    "filter" => {
                        let ft = Type::FnT(vec![elem], Box::new(Type::Bool));
                        self.arg_tys(args, &[ft], span, name)?;
                        rt.clone()
                    }
                    "find" => {
                        let ft = Type::FnT(vec![elem.clone()], Box::new(Type::Bool));
                        self.arg_tys(args, &[ft], span, name)?;
                        Type::OptionT(Box::new(elem))
                    }
                    "any" | "all" => {
                        let ft = Type::FnT(vec![elem], Box::new(Type::Bool));
                        self.arg_tys(args, &[ft], span, name)?;
                        Type::Bool
                    }
                    "fold" => {
                        if args.len() != 2 {
                            return Err(Diagnostic::new(span.clone(), "E3201", "fold takes init and a function"));
                        }
                        let init_t = self.expr(&args[0].value, None)?;
                        let ft = Type::FnT(vec![init_t.clone(), elem], Box::new(init_t.clone()));
                        let at = self.expr(&args[1].value, Some(&ft))?;
                        self.unify(&ft, &at, span, "in fold function")?;
                        init_t
                    }
                    "enumerate" => {
                        self.arg_tys(args, &[], span, name)?;
                        Type::VecT(Box::new(Type::Tuple(vec![Type::Int, elem])))
                    }
                    _ => return Ok(None),
                }
            }
            (Type::MapT(k, v), _) => {
                let (k, v) = ((**k).clone(), (**v).clone());
                match name {
                    "len" => {
                        self.arg_tys(args, &[], span, name)?;
                        Type::Int
                    }
                    "is_empty" => {
                        self.arg_tys(args, &[], span, name)?;
                        Type::Bool
                    }
                    "get" => {
                        self.arg_tys(args, &[k], span, name)?;
                        Type::OptionT(Box::new(v))
                    }
                    "get_or" => {
                        self.arg_tys(args, &[k, v.clone()], span, name)?;
                        v
                    }
                    "has" => {
                        self.arg_tys(args, &[k], span, name)?;
                        Type::Bool
                    }
                    "set" | "insert" => {
                        self.check_mutable_root(recv, span)?;
                        self.arg_tys(args, &[k, v], span, name)?;
                        Type::Unit
                    }
                    "remove" => {
                        self.check_mutable_root(recv, span)?;
                        self.arg_tys(args, &[k], span, name)?;
                        Type::Bool
                    }
                    "keys" => {
                        self.arg_tys(args, &[], span, name)?;
                        Type::VecT(Box::new(k))
                    }
                    "values" => {
                        self.arg_tys(args, &[], span, name)?;
                        Type::VecT(Box::new(v))
                    }
                    "clear" => {
                        self.check_mutable_root(recv, span)?;
                        self.arg_tys(args, &[], span, name)?;
                        Type::Unit
                    }
                    _ => return Ok(None),
                }
            }
            (Type::OptionT(inner), _) => {
                let inner = (**inner).clone();
                match name {
                    "is_some" | "is_none" => {
                        self.arg_tys(args, &[], span, name)?;
                        Type::Bool
                    }
                    "unwrap" => {
                        self.arg_tys(args, &[], span, name)?;
                        inner
                    }
                    "unwrap_or" => {
                        self.arg_tys(args, &[inner.clone()], span, name)?;
                        inner
                    }
                    "map" => {
                        let out = self.fresh();
                        let ft = Type::FnT(vec![inner], Box::new(out.clone()));
                        self.arg_tys(args, &[ft], span, name)?;
                        Type::OptionT(Box::new(self.resolve(&out)))
                    }
                    _ => return Ok(None),
                }
            }
            (Type::ResultT(ok, _), _) => {
                let ok = (**ok).clone();
                match name {
                    "is_ok" | "is_err" => {
                        self.arg_tys(args, &[], span, name)?;
                        Type::Bool
                    }
                    "unwrap" => {
                        self.arg_tys(args, &[], span, name)?;
                        ok
                    }
                    "unwrap_or" => {
                        self.arg_tys(args, &[ok.clone()], span, name)?;
                        ok
                    }
                    "map" => {
                        let out = self.fresh();
                        let err = match rt {
                            Type::ResultT(_, e) => (**e).clone(),
                            _ => unreachable!(),
                        };
                        let ft = Type::FnT(vec![ok], Box::new(out.clone()));
                        self.arg_tys(args, &[ft], span, name)?;
                        Type::ResultT(Box::new(self.resolve(&out)), Box::new(err))
                    }
                    _ => return Ok(None),
                }
            }
            (Type::Json, _) => match name {
                "kind" => {
                    self.arg_tys(args, &[], span, name)?;
                    Type::StringT
                }
                "is_null" | "is_bool" | "is_int" | "is_float" | "is_string" | "is_array" | "is_object" => {
                    self.arg_tys(args, &[], span, name)?;
                    Type::Bool
                }
                "as_int" => {
                    self.arg_tys(args, &[], span, name)?;
                    Type::OptionT(Box::new(Type::Int))
                }
                "as_float" => {
                    self.arg_tys(args, &[], span, name)?;
                    Type::OptionT(Box::new(Type::Float))
                }
                "as_bool" => {
                    self.arg_tys(args, &[], span, name)?;
                    Type::OptionT(Box::new(Type::Bool))
                }
                "as_string" => {
                    self.arg_tys(args, &[], span, name)?;
                    Type::OptionT(Box::new(Type::StringT))
                }
                "get" => {
                    self.arg_tys(args, &[Type::StringT], span, name)?;
                    Type::OptionT(Box::new(Type::Json))
                }
                "at" => {
                    self.arg_tys(args, &[Type::Int], span, name)?;
                    Type::OptionT(Box::new(Type::Json))
                }
                "len" => {
                    self.arg_tys(args, &[], span, name)?;
                    Type::Int
                }
                "stringify" => {
                    self.arg_tys(args, &[], span, name)?;
                    Type::StringT
                }
                _ => return Ok(None),
            },
            (t, "to_string") if t.is_numeric() || matches!(t, Type::Bool | Type::Char) => {
                self.arg_tys(args, &[], span, name)?;
                Type::StringT
            }
            (t, "abs") if t.is_numeric() => {
                self.arg_tys(args, &[], span, name)?;
                t.clone()
            }
            (Type::Int, "to_float") => {
                self.arg_tys(args, &[], span, name)?;
                Type::Float
            }
            (Type::Float, "to_int") => {
                self.arg_tys(args, &[], span, name)?;
                Type::Int
            }
            (Type::Float, "floor" | "ceil" | "round" | "sqrt") => {
                self.arg_tys(args, &[], span, name)?;
                Type::Float
            }
            (Type::Float, "is_nan" | "is_inf") => {
                self.arg_tys(args, &[], span, name)?;
                Type::Bool
            }
            (Type::Char, "code") => {
                self.arg_tys(args, &[], span, name)?;
                Type::Int
            }
            _ => return Ok(None),
        };
        self.ann.calls.insert(e.id, Resolved::Builtin(canon));
        Ok(Some(ty))
    }
}

fn elem_type_of(t: &Type) -> Type {
    match t {
        Type::VecT(e) => (**e).clone(),
        _ => Type::Int,
    }
}
