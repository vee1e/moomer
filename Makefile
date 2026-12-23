PREFIX ?= $(HOME)/.local/bin

moomer: moomer.swift
	swiftc -O -warnings-as-errors moomer.swift -o moomer

test: moomer
	./moomer --test

install: moomer
	mkdir -p "$(PREFIX)"
	cp -f moomer "$(PREFIX)/moomer"

clean:
	rm -f moomer

.PHONY: test install clean
