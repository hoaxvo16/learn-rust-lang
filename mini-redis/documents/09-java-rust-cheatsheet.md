# Chapter 9 — Java ↔ Rust cheatsheet

> Purpose: a quick reference while reading/writing code. No need to read it in
> order. All examples are inspired by mini-redis.

## Table of Contents

1. [Basic syntax](#1-basic-syntax)
2. [Data types & collections](#2-data-types--collections)
3. [Class vs struct/enum/impl](#3-class-vs-structenumimpl)
4. [Null & errors](#4-null--errors)
5. [Strings & bytes](#5-strings--bytes)
6. [Concurrency](#6-concurrency)
7. [Traits & generics](#7-traits--generics)
8. [Modules & build](#8-modules--build)
9. [Testing](#9-testing)
10. [Common compiler errors](#10-common-compiler-errors)
11. [Cargo vs Maven/Gradle](#11-cargo-vs-mavengradle)
12. [Glossary](#12-glossary)
13. [Further resources](#13-further-resources)

## 1. Basic syntax

| Java | Rust |
|------|------|
| `int x = 1;` | `let x: i32 = 1;` (or `let x = 1;`) |
| `final int X = 1;` | `let x = 1;` — immutable by default |
| mutable variable | `let mut x = 1;` |
| `static final int X = 1;` | `const X: i32 = 1;` |
| `void foo() {}` | `fn foo() {}` |
| `int add(int a, int b)` | `fn add(a: i32, b: i32) -> i32` |
| `return x;` | `x` (last expression) or `return x;` |
| `if (x) a else b` | `if x { a } else { b }` (if is an expression) |
| `x ? a : b` | `if x { a } else { b }` |
| `for (int i = 0; i < n; i++)` | `for i in 0..n` |
| `for (T x : list)` | `for x in list` |
| `while (cond)` | `while cond` |
| `switch` | `match` (exhaustive) |
| `this` | `self` |
| `null` | `Option::None` |
| `System.out.println(x)` | `println!("{x}")` |
| `String.format("%d", x)` | `format!("{x}")` |
| `x instanceof T` | `matches!(x, T::Variant(_))` |
| `(T) x` | `match x { T::Variant(v) => v }` |
| `// comment` | `// comment` (doc: `///`) |
| `@Override` | not needed; `impl` makes it clear |

Note: `;` is still needed between statements, but **not** after the last expression
of a function/block when you want to return it.

```rust
fn max(a: i32, b: i32) -> i32 {
    if a > b { a } else { b }   // no ';' -> returned
}
```

## 2. Data types & collections

| Java | Rust | Notes |
|------|------|-------|
| `int` | `i32` | `i64`, `u8`, `usize`... |
| `long` | `i64` | `usize` for indexes/sizes |
| `double` | `f64` | |
| `boolean` | `bool` | |
| `char` (UTF-16) | `char` (Unicode scalar) | 4 bytes |
| `byte[]` | `Vec<u8>` | binary-safe |
| `String` | `String` | owned, UTF-8 |
| — | `&str` | borrowed view |
| `List<T>` | `Vec<T>` | |
| `ArrayDeque<T>` | `VecDeque<T>` | |
| `LinkedList<T>` | - | rarely used; `Vec`/`VecDeque` are better |
| `HashMap<K, V>` | `HashMap<K, V>` | requires `K: Hash + Eq` |
| `HashSet<T>` | `HashSet<T>` | |
| `Optional<T>` | `Option<T>` | |
| `BigInteger` | `num-bigint` crate | not in std |
| `UUID` | `uuid` crate | |
| `regex.Pattern` | `regex` crate | |
| `Object` | `Box<dyn Any>` or an enum | no common inheritance |

Initialization:

```rust
let v = vec![1, 2, 3];
let mut map = HashMap::new();
map.insert("key".to_string(), 42);

let set: HashSet<u8> = [1, 2, 3].into_iter().collect();
```

## 3. Class vs struct/enum/impl

```java
// Java
public class Entry {
    private final byte[] value;
    public Entry(byte[] value) { this.value = value; }
    public int length() { return value.length; }
}
```

```rust
// Rust
struct Entry {
    value: Vec<u8>,
}

impl Entry {
    fn new(value: Vec<u8>) -> Self {
        Entry { value }
    }

    fn length(&self) -> usize {
        self.value.len()
    }
}
```

| Java | Rust |
|------|------|
| `private` field | private by default in a module |
| `public` field | `pub field` |
| constructor | a `new` function (convention) |
| `this.x` | `self.x` |
| read method | `fn f(&self)` |
| mutating method | `fn f(&mut self)` |
| static method | `fn f()` inside `impl` (no self) |
| class inheritance | none; use traits + composition |
| `equals` | `#[derive(PartialEq)]` |
| `hashCode` | `#[derive(Hash)]` |
| `toString` | implement `std::fmt::Display` |
| `@ToString` | `#[derive(Debug)]` (use `{:?}`) |

## 4. Null & errors

| Java | Rust |
|------|------|
| a `T` that may be null | `Option<T>` |
| `Optional<T>` | `Option<T>` |
| `x == null` | `x.is_none()` |
| `x != null` | `x.is_some()` |
| `x.orElse(d)` | `x.unwrap_or(d)` |
| `x.map(f)` | `x.map(f)` |
| `x.flatMap(f)` | `x.and_then(f)` |
| `x.ifPresent(f)` | `if let Some(v) = x { f(v) }` |
| `throw new X()` | `return Err(X)` |
| `try { } catch (E e) { }` | `match result { Ok(v) => ..., Err(e) => ... }` |
| `throws E` | return `Result<T, E>` |
| `finally` | `Drop` (automatic, RAII) |
| `RuntimeException` | `panic!` |
| `assert` | `assert!` / `debug_assert!` |
| `Objects.requireNonNull` | `.expect("message")` |

Common Option/Result methods:

```rust
option.unwrap()            // panics if None
option.unwrap_or_default()
option.map(|v| v + 1)
option.and_then(|v| f(v))
option.ok_or_else(|| err)
option.is_some_and(|v| v > 0)

result?                    // return the error to the caller
result.map_err(|e| ...)
result.ok()                // Option
result.unwrap_or_else(|e| ...)
```

## 5. Strings & bytes

| Java | Rust |
|------|------|
| `String s = "hi";` | `let s = String::from("hi");` or `let s = "hi";` (`&str`) |
| `s.length()` | `s.len()` (bytes) / `s.chars().count()` |
| `s.substring(a, b)` | `&s[a..b]` (byte indexes, mind UTF-8) |
| `s.equals(t)` | `s == t` |
| `s.contains("x")` | `s.contains("x")` |
| `s.split(",")` | `s.split(',')` |
| `s.trim()` | `s.trim()` |
| `s.toUpperCase()` | `s.to_ascii_uppercase()` / `to_uppercase()` |
| `String.valueOf(n)` | `n.to_string()` |
| `Integer.parseInt(s)` | `s.parse::<i32>()` → `Result` |
| `new String(bytes)` | `String::from_utf8(bytes)?` |
| `s.getBytes()` | `s.as_bytes()` |

Common conversions:

```rust
String::from("x")          // &str -> String
"x".to_string()            // &str -> String
s.as_str()                 // String -> &str
bytes.to_vec()             // &[u8] -> Vec<u8>
vec.as_slice()             // Vec<u8> -> &[u8]
String::from_utf8_lossy(&bytes)  // bytes -> text (replaces errors with �)
value.to_string().into_bytes()   // number -> Vec<u8>
```

## 6. Concurrency

| Java | Rust |
|------|------|
| `new Thread(r).start()` | `thread::spawn(move || { ... })` |
| `runnable` / lambda | closure `move ||` |
| `ExecutorService` | not in std; manage threads yourself or use Tokio |
| `synchronized` | `Mutex<T>` |
| `ReentrantLock` | `Mutex<T>` (not reentrant) |
| `try/finally unlock` | guard drops automatically |
| `AtomicLong` | `AtomicU64`/`AtomicUsize` |
| `volatile` | atomic |
| `ConcurrentHashMap` | `Mutex<HashMap>` or the `dashmap` crate |
| shared reference | `Arc<T>` |
| `ThreadLocal` | `thread_local!` macro |
| `CompletableFuture` | `tokio`/`futures` crates |

```rust
use std::sync::{Arc, Mutex};
use std::thread;

let counter = Arc::new(Mutex::new(0));
let mut handles = vec![];

for _ in 0..10 {
    let counter = Arc::clone(&counter);
    handles.push(thread::spawn(move || {
        for _ in 0..100 {
            *counter.lock().unwrap() += 1;
        }
    }));
}

for handle in handles { handle.join().unwrap(); }
println!("{}", *counter.lock().unwrap());   // 1000
```

📌 `Arc::clone` increments the refcount; `Mutex` protects the data; `join` waits for
a thread.

## 7. Traits & generics

| Java | Rust |
|------|------|
| `interface` | `trait` |
| `implements` | `impl Trait for Type` |
| default method | a method with a body in the trait |
| `T extends Comparable<T>` | `T: Ord` |
| wildcard `? extends T` | `impl Trait` / generics |
| interface type | `dyn Trait` |
| method reference `Type::method` | `Type::method` |
| functional interface | `Fn`, `FnMut`, `FnOnce` |

```rust
trait Storage {
    fn get(&self, key: &[u8]) -> Option<Vec<u8>>;

    fn exists(&self, key: &[u8]) -> bool {   // default method
        self.get(key).is_some()
    }
}
```

Generics + bounds:

```rust
fn largest<T: PartialOrd + Copy>(items: &[T]) -> T { ... }
```

## 8. Modules & build

| Java | Rust |
|------|------|
| `package com.foo;` | `mod foo;` (file `foo.rs`) |
| `public` | `pub` |
| package-private | private by default |
| `import a.b.C;` | `use a::b::C;` |
| `src/main/java` | `src/` |
| `pom.xml` / `build.gradle` | `Cargo.toml` |
| Maven dependency | `[dependencies]` in Cargo.toml |
| `mvn package` | `cargo build --release` |
| multi-module | `[workspace]` |
| jar | crate (lib) / binary |
| `target/` | `target/` |

Project structure:

```text
Cargo.toml
src/
  main.rs      <- binary crate
  lib.rs       <- library crate
  foo.rs       <- mod foo (declared with `mod foo;` in lib.rs)
tests/
  it.rs        <- integration test crate
```

## 9. Testing

| JUnit | Rust |
|-------|------|
| `@Test` | `#[test]` |
| test class | `mod tests` / a file in `tests/` |
| `assertEquals(a, b)` | `assert_eq!(a, b)` |
| `assertTrue(x)` | `assert!(x)` |
| `assertFalse(x)` | `assert!(!x)` |
| `assertNull(x)` | `assert!(x.is_none())` |
| `assertThrows(E, () -> ...)` | `matches!(r, Err(...))` |
| `fail("m")` | `panic!("m")` |
| `@BeforeEach` | setup function / `Default` |
| `@Disabled` | `#[ignore]` |
| `mvn test` | `cargo test` |
| run one test | `cargo test name` |

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_numbers() {
        assert_eq!(2 + 2, 4);
    }
}
```

## 10. Common compiler errors

| Code | Message | Cause | Fix |
|------|---------|-------|-----|
| E0502 | cannot borrow as mutable because also borrowed as immutable | Holding `&` while calling something needing `&mut` | `clone()`/`to_vec()`, or narrow the scope |
| E0499 | cannot borrow as mutable more than once | Two `&mut` at the same time | Split scopes, use indexes, or refactor |
| E0382 | use of moved value | Using a variable after a move | `clone()`, reorder, or use `Arc` |
| E0507 | cannot move out of borrowed content | `*x` when x is `&T` | Use `clone()` or match on `&` |
| E0716 | temporary value dropped while borrowed | Reference outlives a temporary | Bind to a variable first |
| E0596 | cannot borrow as mutable | Variable is not `mut`, or the receiver lacks `&mut self` | Add `mut`/fix the receiver |
| E0308 | mismatched types | `String` vs `&str`, `i32` vs `i64` | `.as_str()`, `as i64`, `to_string()` |
| E0277 | trait bound not satisfied | Missing `Debug`, `Clone`, `Hash` | Add `#[derive(...)]` or implement |
| E0433 | failed to resolve module | Missing `mod`/`use` or wrong path | Add `mod`/`use`, check `pub` |
| E0599 | no method named... | Missing trait in scope | `use std::io::Write;` |
| E0425 | cannot find value | Wrong name/out of scope | Check the import/name |
| E0432 | unresolved import | Wrong path | Fix `use` |
| warning | unused variable/import | Not used | Remove it or use `_name` |

The classic E0502 example in the project (chapter 5):

```rust
let value = db.get(key);   // immutable borrow
db.del(key);               // needs mutable -> E0502
```

Fix:

```rust
let value = db.get(key).map(|v| v.to_vec());   // borrow ends here
if value.is_some() {
    db.del(key);
}
```

## 11. Cargo vs Maven/Gradle

| Purpose | Cargo | Maven | Gradle |
|---------|-------|-------|--------|
| Create a project | `cargo new` | archetype | `gradle init` |
| Config file | `Cargo.toml` | `pom.xml` | `build.gradle` |
| Lock file | `Cargo.lock` | (not by default) | lock file |
| Build | `cargo build` | `mvn compile` | `gradle build` |
| Release build | `cargo build --release` | `mvn package` | `gradle assemble` |
| Run | `cargo run` | `mvn exec:java` | `gradle run` |
| Test | `cargo test` | `mvn test` | `gradle test` |
| Format | `cargo fmt` | spotless plugin | spotless |
| Lint | `cargo clippy` | checkstyle | checkstyle |
| Docs | `cargo doc --open` | javadoc | javadoc |
| Add a dependency | `cargo add serde` | edit pom | edit build.gradle |
| Run one test | `cargo test name` | `-Dtest=...` | `--tests ...` |

The project's minimal `Cargo.toml`:

```toml
[package]
name = "mini-redis"
version = "0.1.0"
edition = "2021"

[dependencies]
# std-only, no dependencies needed
```

## 12. Glossary

| Term | Meaning | Closest Java concept |
|------|---------|----------------------|
| ownership | The right to own a value | None (GC) |
| borrow | Lend a reference | Pass a reference |
| move | Transfer ownership | Copy a reference (different) |
| drop | Free on scope exit | GC / close |
| lifetime | A label for how long a reference lives | None |
| trait | Interface + more | Interface |
| impl | A block implementing methods/traits | Class body |
| crate | A compilation unit | Module / jar |
| macro | Code that generates code | Annotation processor |
| derive | Automatically generate an impl | Lombok |
| pattern matching | Destructure + type check | `instanceof` + switch |
| RAII | Resources tied to scope | try-with-resources |
| zero-cost abstraction | An abstraction with no runtime cost | (JIT optimization) |
| monomorphization | Generate code per generic type | Type erasure (different) |
| panic | An unrecoverable error | `RuntimeException` |
| `?` operator | Shorthand for Result handling | automatic `throws` |

## 13. Further resources

- **The Rust Programming Language** (official book):
  <https://doc.rust-lang.org/book/>
- **Rust by Example**: <https://doc.rust-lang.org/rust-by-example/>
- **Rustlings** (interactive exercises): <https://github.com/rust-lang/rustlings>
- **Rust API docs**: <https://doc.rust-lang.org/std/>
- **Async Rust / Tokio**: <https://tokio.rs/tokio/tutorial>
- **Rust Design Patterns**: <https://rust-unofficial.github.io/patterns/>
- **Error handling**: `thiserror` crate (libraries), `anyhow` (applications)
- **Clippy lints**: `cargo clippy -- -W clippy::pedantic`

Final advice:

1. **Do not fight the borrow checker.** When it blocks you, the data design is
   usually not right — change the design, do not work around it with `clone()`
   everywhere.
2. **Write tests early.** The Rust compiler catches many errors, but not logic
   errors.
3. **Read error messages carefully.** Rust gives very good fix suggestions; read all
   of them instead of guessing.
4. **Learn by extending the project.** Each new command teaches you a new corner of
   the language.

Go back to the [documentation README](./README.md) or [Chapter 8](./08-exercises-and-roadmap.md)
to choose the next exercise.
