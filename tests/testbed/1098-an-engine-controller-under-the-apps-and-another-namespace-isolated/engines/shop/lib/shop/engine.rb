module Shop
  class Engine < ::Rails::Engine
    isolate_namespace Admin
  end
end
