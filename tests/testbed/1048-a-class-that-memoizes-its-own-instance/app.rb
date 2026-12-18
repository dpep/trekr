class Settings
  def self.instance
    @instance ||= new
  end

  def theme = :dark
end

class Cache
  class << self
    def current = @@current ||= new

    def build = new

    def made = self.new

    def swapped
      @swapped ||= new
    end

    def swap
      @swapped = Settings.new
    end
  end

  def read = 1
end

class SubSettings < Settings
  def extra = 1
end

module Registry
  extend ActiveSupport::Concern

  class_methods do
    def registry
      @registry ||= new
    end
  end
end

class Widget
  include Registry

  def size = 1

  # An instance has no `new`: this is Widget's own, whatever it returns.
  def copy
    @copy ||= new
  end
end

Settings.instance.theme
settings = Settings.instance
settings.theme
SubSettings.instance.extra
Cache.current.read
Cache.build.read
Cache.made.read
Cache.swapped.read
Widget.registry.size
Widget.new.copy.size
