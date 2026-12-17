(module
  (memory (export "memory") 1 1)
  (data (i32.const 0) "/usr/bin/git")
  (data (i32.const 32) "/usr/bin/sha256sum")
  (data (i32.const 64) "/bin/busybox")
  (func $equals (param $ptr i32) (param $expected i32) (param $len i32) (result i32)
    (local $i i32)
    (block $different
      (loop $next
        (br_if $different
          (i32.ne (i32.load8_u (i32.add (local.get $ptr) (local.get $i)))
                  (i32.load8_u (i32.add (local.get $expected) (local.get $i)))))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br_if $next (i32.lt_u (local.get $i) (local.get $len))))
      (return (i32.const 1)))
    (i32.const 0))
  (func (export "classify") (param $ptr i32) (param $len i32) (result i32)
    (if (i32.and (i32.eq (local.get $len) (i32.const 12)) (call $equals (local.get $ptr) (i32.const 0) (i32.const 12)))
      (then (return (i32.const 1))))
    (if (i32.and (i32.eq (local.get $len) (i32.const 18)) (call $equals (local.get $ptr) (i32.const 32) (i32.const 18)))
      (then (return (i32.const 2))))
    (if (i32.and (i32.eq (local.get $len) (i32.const 12)) (call $equals (local.get $ptr) (i32.const 64) (i32.const 12)))
      (then (return (i32.const 3))))
    (i32.const 0)))
