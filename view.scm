;; ddt: drawing a native terminal into a rectangle of Helix's screen, and
;; forwarding Helix events to it. Layout (pane, full screen) lives in ddt.scm.
(require-builtin helix/components)

(require "ddt/native.scm")
(require "ddt/keyspec.scm")

(provide draw-term!
         term-cursor-at
         forward-key!
         forward-mouse!
         wheel!
         key-matches?
         mouse-in-rect?)

(define (nth v i)
  (if (vector? v) (vector-ref v i) (list-ref v i)))

(define (as-list v)
  (if (vector? v) (vector->list v) v))

(define (flag? flags bit)
  (odd? (quotient flags bit)))

;; -1 default, 0-255 indexed, 256 + 0xRRGGBB truecolour. Default and
;; indexed colours are left to the outer terminal, so the shell looks the
;; same as it does outside Helix.
(define (->color n)
  (cond
    [(< n 0) #f]
    [(< n 256) (Color/Indexed n)]
    [else
     (let ([v (- n 256)])
       (Color/rgb (quotient v 65536) (modulo (quotient v 256) 256) (modulo v 256)))]))

(define (run-style fg bg flags)
  (let* ([s (style)]
         [s (let ([c (->color fg)]) (if c (style-fg s c) s))]
         [s (let ([c (->color bg)]) (if c (style-bg s c) s))]
         [s (if (flag? flags 1) (style-with-bold s) s)]
         [s (if (flag? flags 2) (style-with-italics s) s)]
         [s (if (flag? flags 4) (style-underline-style s Underline/Line) s)]
         [s (if (flag? flags 8) (style-with-reversed s) s)]
         [s (if (flag? flags 16) (style-with-dim s) s)])
    s))

;;@doc
;; Resize the terminal to `r` and draw its screen there.
(define (draw-term! t r buf)
  (term-resize! t (area-height r) (area-width r))
  (buffer/clear buf r)
  (define x0 (area-x r))
  (define y0 (area-y r))
  (for-each (lambda (run)
              (frame-set-string! buf
                                 (+ x0 (nth run 1))
                                 (+ y0 (nth run 0))
                                 (nth run 2)
                                 (run-style (nth run 3) (nth run 4) (nth run 5))))
            (as-list (term-runs t))))

;;@doc
;; The terminal's cursor as a Helix position inside `r`, or #f when hidden.
(define (term-cursor-at t r)
  (let ([c (term-cursor t)])
    (if (nth c 2)
        (position (+ (area-y r) (nth c 0)) (+ (area-x r) (nth c 1)))
        #f)))

(define key-names
  (list (cons key-event-enter? "enter")
        (cons key-event-tab? "tab")
        (cons key-event-backspace? "backspace")
        (cons key-event-escape? "escape")
        (cons key-event-up? "up")
        (cons key-event-down? "down")
        (cons key-event-left? "left")
        (cons key-event-right? "right")
        (cons key-event-home? "home")
        (cons key-event-end? "end")
        (cons key-event-insert? "insert")
        (cons key-event-delete? "delete")
        (cons key-event-page-up? "page-up")
        (cons key-event-page-down? "page-down")))

(define (key-name event)
  (let loop ([ks key-names])
    (cond
      [(null? ks)
       (let floop ([n 1])
         (cond
           [(> n 12) #f]
           [(key-event-F? event n) (string-append "f" (number->string n))]
           [else (floop (+ n 1))]))]
      [((car (car ks)) event) (cdr (car ks))]
      [else (loop (cdr ks))])))

(define (event-mods event)
  (or (key-event-modifier event) 0))

(define (without-shift mods)
  (if (odd? mods) (- mods 1) mods))

;;@doc
;; Whether key event `event` is the parsed key `spec` (see keyspec.scm).
;; Character keys ignore Shift (it is in the character); Ctrl keys also
;; match their legacy alias (C-\ arrives as C-4).
(define (key-matches? spec event)
  (and (key-event? event)
       (let ([ch (key-event-char event)]
             [mods (event-mods event)]
             [want-ch (key-spec-char spec)])
         (if want-ch
             (and ch
                  (= (without-shift mods) (without-shift (key-spec-mods spec)))
                  (or (equal? ch want-ch)
                      (and (flag? mods MOD-CTRL) (equal? ch (legacy-alias want-ch)))))
             (and (not ch)
                  (equal? (key-name event) (key-spec-name spec))
                  (= mods (key-spec-mods spec)))))))

;;@doc
;; Send a key event to the terminal.
(define (forward-key! t event)
  (let ([ch (key-event-char event)]
        [mods (event-mods event)])
    (if ch
        (term-key! t "char" (string ch) mods)
        (let ([name (key-name event)])
          (when name
            (term-key! t name "" mods))))))

(define (mouse-in-rect? event r)
  (let ([row (event-mouse-row event)]
        [col (event-mouse-col event)])
    (and r
         row
         col
         (>= row (area-y r))
         (>= col (area-x r))
         (< row (+ (area-y r) (area-height r)))
         (< col (+ (area-x r) (area-width r))))))

;;@doc
;; Send a mouse event inside `r` to the terminal (when it asked for mouse
;; reports).
(define (forward-mouse! t r event)
  (let ([kind (event-mouse-kind event)])
    (when (and kind (mouse-in-rect? event r))
      (term-mouse! t
                   kind
                   (- (event-mouse-row event) (area-y r))
                   (- (event-mouse-col event) (area-x r))
                   (or (key-event-modifier event) 0)))))

;;@doc
;; The mouse wheel: up? #t scrolls up. Reports it to a program that wants
;; the mouse, sends arrow keys to a full-screen one that doesn't (less,
;; man), and otherwise scrolls back through the history.
(define (wheel! t r event up?)
  (let ([mode (term-wheel-mode t)])
    (cond
      [(equal? mode "report") (forward-mouse! t r event)]
      [(equal? mode "arrows")
       (term-key! t (if up? "up" "down") "" 0)
       (term-key! t (if up? "up" "down") "" 0)
       (term-key! t (if up? "up" "down") "" 0)]
      [else (term-scroll! t (if up? 3 -3))])))
