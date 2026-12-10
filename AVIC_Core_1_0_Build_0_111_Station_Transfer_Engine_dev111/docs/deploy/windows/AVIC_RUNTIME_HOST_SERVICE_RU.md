# Установка AVIC Runtime Host как Windows Service

Статус: инструкция для DEV345; Host проверяет ACL при старте, но installer и автоматическое ACL provisioning ещё не поставляются.

## Требования

- Отдельная локальная учётная запись Host service и отдельная учётная запись AVIC Core.
- Обе учётные записи должны иметь постоянные User SID. На текущем этапе Named Pipe listener сравнивает TokenUser SID; membership-only service SID из TokenGroups пока не используется.
- Владелец Host-managed файлов/каталогов — Host account, SYSTEM или локальные Administrators.
- DACL каждого Host-managed объекта должен быть явным (без inherited ACE) и содержать только allow ACE для Host account, SYSTEM и локальных Administrators.
- Host account получает необходимые рабочие права, но не WRITE_DAC/WRITE_OWNER; SYSTEM и Administrators могут иметь полный контроль.
- Core account и любые другие пользователи не должны иметь ACE на Registry, Worker binaries, state directory, runtime directory, generation ledger или watchdog journal.
- Worker executables находятся непосредственно в одном выделенном worker_root каталоге; вложенные пути не поддерживаются проверкой ACL текущей версии.
- State directory доступен Host account на запись; runtime directory защищён тем же ACL-контрактом.

## Регистрация службы

Служба имеет имя AVICRuntimeHost и запускает тот же executable в SCM mode. Параметры конфигурации передаются в ImagePath службы; --console используется только для ручного запуска/отладки и не должен присутствовать в ImagePath.

Пример (подставить реальные пути, SID и SHA-256; пароль сервисной учётной записи задаётся защищённым способом при установке):

~~~powershell
sc.exe create AVICRuntimeHost binPath= '"C:\Program Files\AVIC\avic-runtime-host.exe" --config "C:\ProgramData\AVIC\workers.json" --config-sha256 REPLACE_WITH_PINNED_SHA256 --state-dir "C:\ProgramData\AVIC\RuntimeHost\state" --runtime-dir "C:\ProgramData\AVIC\RuntimeHost\runtime" --installation-id INSTALLATION_ID --host-sid HOST_USER_SID --core-sid CORE_USER_SID' start= auto obj= '.\avic-runtime'
sc.exe failure AVICRuntimeHost reset= 86400 actions= restart/1000/restart/5000/restart/15000
sc.exe start AVICRuntimeHost
~~~

Проверить, что TokenUser SID процесса службы совпадает с --host-sid, а TokenUser SID процесса AVIC Core совпадает с --core-sid. Не подменять эти значения SID группы, если группа не является TokenUser.

## Named Pipe security

- Pipe name фиксированного локального префикса \\.\pipe\avic-runtime-host-.
- Удалённые клиенты запрещены.
- DACL разрешает Host service user и указанный Core user SID.
- Клиент impersonation выполняется после получения bounded frame, но до JSON parse/dispatch.
- Host сравнивает TokenUser SID с allowlist; неизвестный SID не достигает dispatch.
- Нельзя давать Core право изменять Worker Registry или Worker binaries.

## Запуск в console mode

Для ручной диагностики запустить executable с теми же параметрами и дополнительным --console. В этом режиме обработчики CTRL+C/CTRL+BREAK инициируют штатное завершение. В SCM режиме обработчик STOP/SHUTDOWN переводит service status в STOP_PENDING и завершает Worker process trees через Supervisor.

## Не закрыто

- Автоматический installer с provisioning ACL, service account, права Log on as a service и ротацией pinned digest.
- Проверка service SID в TokenGroups для виртуальных service accounts.
- Windows Python Named Pipe client и DriverManager integration.
- Проверки crash/restart на реальной Windows VM и service-account acceptance.
