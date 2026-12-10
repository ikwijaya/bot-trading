.PHONY: help windows-portable windows-installer

help:
	@echo "make windows-portable    Bangun dist/windows-portable dan dist/trade-bot-windows-portable.zip"
	@echo "make windows-installer   Bangun installer Windows NSIS dist/TradeBot-Setup.exe (butuh makensis)"

windows-portable:
	./scripts/build-windows-portable.sh

windows-installer:
	./scripts/build-windows-installer.sh
