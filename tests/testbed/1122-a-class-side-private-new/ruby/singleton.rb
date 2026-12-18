module Singleton
  module SingletonClassMethods
    def instance
      @singleton__instance__ || @singleton__mutex__.synchronize { @singleton__instance__ ||= new }
    end
  end

  def self.module_with_class_methods
    SingletonClassMethods
  end

  module SingletonClassProperties
    private

    def included(klass)
      super
      klass.extend module_with_class_methods
    end
  end
  extend SingletonClassProperties
end
