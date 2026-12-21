module Rails
  def self.application
    @application ||= (app_class.instance if app_class)
  end

  class Railtie
    def configure(&block)
      instance_eval(&block)
    end
  end

  class Engine < Railtie
    def routes
      @routes ||= ActionDispatch::Routing::RouteSet.new
    end
  end

  class Application < Engine
    def config
      @config
    end
  end
end
