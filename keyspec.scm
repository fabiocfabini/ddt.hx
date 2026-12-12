;; ddt: key strings in Helix's notation ("C-\\", "A-t", "C-A-up", "S-pageup")
;; parsed into (mods char name): mods are Helix KeyModifiers bits (shift 1,
;; ctrl 2, alt 4, super 8); char is set for a character key, name for a
;; named key ("enter", "page-up", "f5", ...). Pure Scheme: no Helix imports.

(provide parse-key
         key-spec-mods
         key-spec-char
         key-spec-name
         legacy-alias
         helix-key-strings
         MOD-SHIFT
         MOD-CTRL
         MOD-ALT
         MOD-SUPER)

(define MOD-SHIFT 1)
(define MOD-CTRL 2)
(define MOD-ALT 4)
(define MOD-SUPER 8)

(define (key-spec-mods k) (list-ref k 0))
(define (key-spec-char k) (list-ref k 1))
(define (key-spec-name k) (list-ref k 2))

(define (letter? c)
  (not (char=? (char-upcase c) (char-downcase c))))

(define (mod-bit c)
  (cond
    [(char=? c #\C) MOD-CTRL]
    [(char=? c #\A) MOD-ALT]
    [(char=? c #\M) MOD-ALT]
    [(char=? c #\S) MOD-SHIFT]
    [(char=? c #\D) MOD-SUPER]
    [else #f]))

;; Helix's key names -> the names ddt's view gives key events.
(define NAMED
  (list (cons "ret" "enter")
        (cons "enter" "enter")
        (cons "tab" "tab")
        (cons "backspace" "backspace")
        (cons "esc" "escape")
        (cons "escape" "escape")
        (cons "up" "up")
        (cons "down" "down")
        (cons "left" "left")
        (cons "right" "right")
        (cons "home" "home")
        (cons "end" "end")
        (cons "ins" "insert")
        (cons "insert" "insert")
        (cons "del" "delete")
        (cons "delete" "delete")
        (cons "pageup" "page-up")
        (cons "page-up" "page-up")
        (cons "pagedown" "page-down")
        (cons "page-down" "page-down")))

(define (f-key name)
  (and (> (string-length name) 1)
       (char=? (string-ref name 0) #\f)
       (let ([n (string->number (substring name 1 (string-length name)))])
         (and n (>= n 1) (<= n 12) name))))

;;@doc
;; Parse a Helix key string. Errors on a string it can't read.
(define (parse-key str)
  (let loop ([s str]
             [mods 0])
    (let ([n (string-length s)])
      (cond
        ;; "C-..." etc., but a lone "-" or "C--" is the minus key.
        [(and (>= n 3) (char=? (string-ref s 1) #\-) (mod-bit (string-ref s 0)))
         (loop (substring s 2 n) (+ mods (mod-bit (string-ref s 0))))]
        [(= n 1)
         (let ([c (string-ref s 0)])
           (if (and (letter? c) (odd? mods))
               (list mods (char-upcase c) #f)
               (list mods c #f)))]
        [else
         (let* ([lower (string-downcase s)]
                [named (assoc lower NAMED)])
           (cond
             [named (list mods #f (cdr named))]
             [(f-key lower) (list mods #f lower)]
             [(equal? lower "space") (list mods #\space #f)]
             [(equal? lower "minus") (list mods #\- #f)]
             [else (error "ddt: unknown key" str)]))]))))

;;@doc
;; Legacy terminals send C-\ C-] C-^ C-_ as 0x1c-0x1f, which crossterm
;; reports as C-4 .. C-7.
(define (legacy-alias ch)
  (cond
    [(equal? ch #\\) #\4]
    [(equal? ch #\]) #\5]
    [(equal? ch #\^) #\6]
    [(equal? ch #\_) #\7]
    [else ch]))

;;@doc
;; The key strings to bind in Helix's keymap for `str`: itself, plus the
;; legacy alias when it is a Ctrl key that has one (C-\ also binds C-4).
(define (helix-key-strings str)
  (let* ([k (parse-key str)]
         [c (key-spec-char k)])
    (if (and c
             (odd? (quotient (key-spec-mods k) MOD-CTRL))
             (not (equal? (legacy-alias c) c)))
        ;; Same modifiers, last character swapped: "C-A-\\" -> "C-A-4".
        (list str
              (string-append (substring str 0 (- (string-length str) 1))
                             (string (legacy-alias c))))
        (list str))))
